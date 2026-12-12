//! `GET /api/v1/search`: FTS5 trigram search with a LIKE fallback for 1-2 character terms
//! (contract "Query rules").

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::items::{ItemRec, item_cols, parse_limit};
use crate::router::{AppState, json_response};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use workspace_core::search_query::{SearchPlan, leading_snippet, make_snippet, parse_query_with};
use workspace_core::text::nfc_string;
use workspace_core::time::{day_bounds, fmt_ts, parse_date, parse_ts};
use workspace_core::{Kind, Source};

const SNIPPET_CHARS: usize = 160;

#[derive(Deserialize, Default)]
pub struct SearchParams {
    q: Option<String>,
    kind: Option<String>,
    tag: Option<String>,
    project: Option<String>,
    source: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

/// Filters after merging URL parameters with inline `tag:` / `project:` / ... terms.
#[derive(Default, Clone)]
pub struct Filters {
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub project: Option<String>,
    pub source: Option<String>,
    /// Inclusive journal dates (`YYYY-MM-DD`), compared with `local_date`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// The same range as UTC instants (`from_ts <= t < to_ts`), compared with `updated_at`
    /// of items that have no `local_date`. Filled by [`Filters::set_range`].
    pub from_ts: Option<String>,
    pub to_ts: Option<String>,
}

impl Filters {
    /// Set the date range from journal dates, computing the matching UTC instants with the
    /// owner's time zone and day boundary.
    pub fn set_range(&mut self, cfg: &Config, from: Option<&str>, to: Option<&str>) {
        self.from = from.map(str::to_string);
        self.to = to.map(str::to_string);
        self.from_ts = from
            .and_then(|d| day_bounds(d, &cfg.tz, cfg.day_boundary_hour))
            .map(|(start, _)| fmt_ts(start));
        self.to_ts = to
            .and_then(|d| day_bounds(d, &cfg.tz, cfg.day_boundary_hour))
            .map(|(_, end)| fmt_ts(end));
    }
}

/// The date a search result is filed under: its journal day, or else the journal day of its
/// last change (pages and undated tasks have no `local_date`).
pub fn result_date(cfg: &Config, rec: &ItemRec) -> String {
    match &rec.local_date {
        Some(d) => d.clone(),
        None => parse_ts(&rec.updated_at)
            .map(|ms| cfg.local_date(ms))
            .unwrap_or_else(|| rec.updated_at.chars().take(10).collect()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// No text: list by recency.
    Recent,
    /// Whole query as one FTS phrase.
    Phrase,
    /// Long terms via FTS, short terms via LIKE.
    Terms,
    /// Every term is short: filtered LIKE scan ordered by recency.
    Scan,
}

const LIKE_CLAUSE: &str = "(i.title LIKE ? ESCAPE '\\' OR i.body_md LIKE ? ESCAPE '\\' OR i.search_extra LIKE ? ESCAPE '\\')";

/// Build either the page query (`count = false`) or the matching count query.
fn build(mode: Mode, plan: &SearchPlan, f: &Filters, count: bool, limit: i64, offset: i64) -> QueryBuilder<Sqlite> {
    let select = if count {
        "SELECT COUNT(*)"
    } else {
        concat!("SELECT ", item_cols!())
    };
    let fts = matches!(mode, Mode::Phrase | Mode::Terms);
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(select);
    if fts {
        qb.push(" FROM item_fts JOIN item i ON i.pk = item_fts.rowid WHERE item_fts MATCH ");
        let expr = if mode == Mode::Phrase {
            plan.phrase_match()
        } else {
            plan.terms_match()
        };
        qb.push_bind(expr.unwrap_or_default());
        qb.push(" AND i.deleted_at IS NULL");
    } else {
        qb.push(" FROM item i WHERE i.deleted_at IS NULL");
    }
    if matches!(mode, Mode::Terms | Mode::Scan) {
        for pattern in plan.short_like_patterns() {
            // The clause has three placeholders; bind the pattern for each.
            let mut parts = LIKE_CLAUSE.split('?');
            qb.push(" AND ").push(parts.next().unwrap_or_default());
            for part in parts {
                qb.push_bind(pattern.clone()).push(part);
            }
        }
    }
    if let Some(v) = &f.kind {
        qb.push(" AND i.kind = ").push_bind(v.as_str());
    }
    if let Some(v) = &f.project {
        qb.push(" AND i.project = ").push_bind(v.as_str());
    } else {
        qb.push(crate::projects::NOT_HIDDEN);
    }
    if let Some(v) = &f.source {
        qb.push(" AND i.source = ").push_bind(v.as_str());
    }
    if let Some(v) = &f.tag {
        qb.push(" AND EXISTS (SELECT 1 FROM item_tag xt JOIN tag x ON x.id = xt.tag_id WHERE xt.item_pk = i.pk AND x.name = ")
            .push_bind(v.as_str())
            .push(")");
    }
    // An item's date is its journal day, or else the journal day of its last change
    // (see `result_date`): compare `local_date` as a date and `updated_at` as an instant.
    if let Some(v) = &f.from {
        let ts = f.from_ts.clone().unwrap_or_else(|| format!("{v}T00:00:00.000Z"));
        qb.push(" AND (CASE WHEN i.local_date IS NOT NULL THEN i.local_date >= ")
            .push_bind(v.as_str())
            .push(" ELSE i.updated_at >= ")
            .push_bind(ts)
            .push(" END)");
    }
    if let Some(v) = &f.to {
        let ts = f.to_ts.clone().unwrap_or_else(|| format!("{v}T23:59:59.999Z"));
        qb.push(" AND (CASE WHEN i.local_date IS NOT NULL THEN i.local_date <= ")
            .push_bind(v.as_str())
            .push(" ELSE i.updated_at < ")
            .push_bind(ts)
            .push(" END)");
    }
    if !count {
        if fts {
            // bm25 is negative (more negative = better). Title matches weigh most; recent
            // items get up to 50% extra, fading over about a month.
            qb.push(
                " ORDER BY bm25(item_fts, 10.0, 1.0, 2.0) * (1.0 + 0.5 / (1.0 + MAX(0.0, julianday('now') - julianday(i.updated_at)) / 30.0)), i.pk DESC",
            );
        } else {
            qb.push(" ORDER BY i.updated_at DESC, i.pk DESC");
        }
        qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    }
    qb
}

async fn run(
    pool: &SqlitePool,
    mode: Mode,
    plan: &SearchPlan,
    f: &Filters,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ItemRec>, i64), sqlx::Error> {
    let total: i64 = build(mode, plan, f, true, 0, 0).build_query_scalar().fetch_one(pool).await?;
    if total == 0 {
        return Ok((Vec::new(), 0));
    }
    let rows: Vec<ItemRec> = build(mode, plan, f, false, limit, offset).build_query_as().fetch_all(pool).await?;
    Ok((rows, total))
}

fn snippet_for(rec: &ItemRec, needles: &[&str]) -> String {
    if !needles.is_empty() {
        if let Some(s) = make_snippet(&rec.body_md, needles, SNIPPET_CHARS) {
            return s;
        }
        if let Some(s) = make_snippet(&rec.search_extra, needles, SNIPPET_CHARS) {
            return s;
        }
    }
    leading_snippet(&rec.body_md, SNIPPET_CHARS)
}

/// Run a search. Returns the page of items with their snippets and the total match count.
pub async fn search_items(
    pool: &SqlitePool,
    q: &str,
    filters: Filters,
    limit: i64,
    offset: i64,
) -> Result<(Vec<(ItemRec, String)>, i64), sqlx::Error> {
    search_items_with(pool, q, filters, limit, offset, true).await
}

/// [`search_items`]; with `inline_filters` false, words like `tag:x` in `q` are searched for as
/// text instead of being taken as filters.
pub async fn search_items_with(
    pool: &SqlitePool,
    q: &str,
    mut filters: Filters,
    limit: i64,
    offset: i64,
    inline_filters: bool,
) -> Result<(Vec<(ItemRec, String)>, i64), sqlx::Error> {
    let plan = parse_query_with(q, inline_filters);
    // Inline filters fill in whatever the URL parameters left open.
    filters.tag = filters.tag.or_else(|| plan.filters.tag.clone());
    filters.project = filters.project.or_else(|| plan.filters.project.clone());
    filters.kind = filters.kind.or_else(|| plan.filters.kind.clone());
    filters.source = filters.source.or_else(|| plan.filters.source.clone());

    let (rows, total, needles): (Vec<ItemRec>, i64, Vec<&str>) = if plan.is_empty() {
        let (rows, total) = run(pool, Mode::Recent, &plan, &filters, limit, offset).await?;
        (rows, total, Vec::new())
    } else {
        let mut found = None;
        if plan.phrase_match().is_some() {
            let (rows, total) = run(pool, Mode::Phrase, &plan, &filters, limit, offset).await?;
            if total > 0 {
                found = Some((rows, total, vec![plan.text.as_str()]));
            }
        }
        match found {
            Some(hit) => hit,
            // A single long term that found nothing as a phrase cannot find more as a term.
            None if plan.short_terms.is_empty() && plan.long_terms.len() <= 1 => (Vec::new(), 0, Vec::new()),
            None => {
                let mode = if plan.long_terms.is_empty() { Mode::Scan } else { Mode::Terms };
                let (rows, total) = run(pool, mode, &plan, &filters, limit, offset).await?;
                (rows, total, plan.all_terms())
            }
        }
    };
    let results = rows
        .into_iter()
        .map(|rec| {
            let snippet = snippet_for(&rec, &needles);
            (rec, snippet)
        })
        .collect();
    Ok((results, total))
}

fn opt(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// `GET /api/v1/search`
pub async fn search(State(state): State<AppState>, Query(p): Query<SearchParams>) -> ApiResult<Response> {
    let mut filters = Filters::default();
    if let Some(kind) = opt(&p.kind) {
        Kind::parse(kind).ok_or_else(|| ApiError::bad_request(format!("kind: 알 수 없는 값입니다: {kind}")))?;
        filters.kind = Some(kind.to_string());
    }
    if let Some(source) = opt(&p.source) {
        Source::parse(source).ok_or_else(|| ApiError::bad_request(format!("source: 알 수 없는 값입니다: {source}")))?;
        filters.source = Some(source.to_string());
    }
    filters.tag = opt(&p.tag).map(|t| nfc_string(t.trim_start_matches('#')));
    filters.project = opt(&p.project).map(nfc_string);
    let mut range: [Option<String>; 2] = [None, None];
    for (raw, slot) in [&p.from, &p.to].into_iter().zip(range.iter_mut()) {
        if let Some(d) = opt(raw) {
            *slot = Some(
                parse_date(d)
                    .ok_or_else(|| ApiError::bad_request("from, to 는 YYYY-MM-DD 형식이어야 합니다."))?
                    .to_string(),
            );
        }
    }
    filters.set_range(&state.cfg, range[0].as_deref(), range[1].as_deref());
    let limit = parse_limit(p.limit.as_deref(), 50, 200)?;
    let offset = parse_limit(p.offset.as_deref(), 0, i64::MAX)?;
    let q = p.q.unwrap_or_default();
    if q.chars().count() > 500 {
        return Err(ApiError::bad_request("검색어가 너무 깁니다."));
    }
    let (rows, total) = search_items(&state.db.r, &q, filters, limit, offset).await?;
    let results: Vec<_> = rows
        .iter()
        .map(|(rec, snippet)| json!({"item": rec.lite(), "snippet": snippet, "date": result_date(&state.cfg, rec)}))
        .collect();
    Ok(json_response(StatusCode::OK, &json!({"results": results, "total": total})))
}
