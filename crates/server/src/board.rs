//! The status board ("칸반"): `GET /api/v1/board`.
//!
//! Every item that has a progress state (`work_state`), whatever its kind, grouped by that
//! state. A card is moved with `PATCH /api/v1/items/{id}` (`work_state`, `sort_key`).

use crate::error::{ApiError, ApiResult};
use crate::items::{ItemLite, ItemRec, WORK_STATES, item_cols_lite};
use crate::router::{AppState, json_response};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::{QueryBuilder, Sqlite};
use workspace_core::Kind;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, now_ms};

/// How far back finished and cancelled cards are shown by default.
const DEFAULT_DONE_DAYS: i64 = 30;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Deserialize, Default)]
pub struct BoardParams {
    project: Option<String>,
    tag: Option<String>,
    kind: Option<String>,
    done_days: Option<String>,
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// `GET /api/v1/board?project=&tag=&kind=&done_days=30`
pub async fn board(State(state): State<AppState>, Query(p): Query<BoardParams>) -> ApiResult<Response> {
    let done_days = match nonempty(&p.done_days) {
        None => DEFAULT_DONE_DAYS,
        Some(s) => s
            .parse::<i64>()
            .ok()
            .filter(|n| (0..=36_500).contains(n))
            .ok_or_else(|| ApiError::bad_request("done_days 는 0 이상의 정수여야 합니다."))?,
    };
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(concat!(
        "SELECT ",
        item_cols_lite!(),
        " FROM item i WHERE i.work_state IS NOT NULL AND i.deleted_at IS NULL"
    ));
    if let Some(kind) = nonempty(&p.kind) {
        if Kind::parse(kind).is_none() {
            return Err(ApiError::bad_request(format!("kind: 알 수 없는 값입니다: {kind}")));
        }
        qb.push(" AND i.kind = ").push_bind(kind.to_string());
    }
    if let Some(project) = nonempty(&p.project) {
        qb.push(" AND i.project = ").push_bind(nfc_string(project));
    } else {
        qb.push(crate::projects::NOT_HIDDEN);
    }
    if let Some(tag) = nonempty(&p.tag) {
        qb.push(" AND EXISTS (SELECT 1 FROM item_tag xt JOIN tag x ON x.id = xt.tag_id WHERE xt.item_pk = i.pk AND x.name = ")
            .push_bind(nfc_string(tag.trim_start_matches('#')))
            .push(")");
    }
    qb.push(" ORDER BY i.sort_key IS NULL, i.sort_key, i.work_state_at DESC, i.pk DESC");

    let mut conn = state.db.r.acquire().await?;
    let rows: Vec<ItemRec> = qb.build_query_as().fetch_all(&mut *conn).await?;
    // The filter offers every project that has a card, also while one of them is selected.
    let projects: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT project FROM item WHERE work_state IS NOT NULL AND deleted_at IS NULL AND project IS NOT NULL \
         AND project NOT IN (SELECT name FROM project_hidden) ORDER BY project",
    )
    .fetch_all(&mut *conn)
    .await?;

    // Finished and cancelled work leaves the board after a while; the counts still say how
    // much there is.
    let cutoff = (done_days > 0).then(|| fmt_ts(now_ms() - done_days * DAY_MS));
    let mut columns: Vec<Vec<ItemLite<'_>>> = WORK_STATES.iter().map(|_| Vec::new()).collect();
    let mut counts = [0u64; WORK_STATES.len()];
    for rec in &rows {
        let Some(idx) = WORK_STATES.iter().position(|s| Some(*s) == rec.work_state.as_deref()) else {
            continue;
        };
        counts[idx] += 1;
        let closed = matches!(WORK_STATES[idx], "done" | "cancelled");
        if closed
            && let Some(cutoff) = &cutoff
            && rec.work_state_at.as_deref().is_some_and(|at| at < cutoff.as_str())
        {
            continue;
        }
        columns[idx].push(rec.lite());
    }
    let mut columns_out = Map::new();
    let mut counts_out = Map::new();
    for (idx, name) in WORK_STATES.iter().enumerate() {
        columns_out.insert(name.to_string(), serde_json::to_value(&columns[idx])?);
        counts_out.insert(name.to_string(), json!(counts[idx]));
    }
    Ok(json_response(
        StatusCode::OK,
        &json!({"columns": Value::Object(columns_out), "counts": Value::Object(counts_out), "projects": projects}),
    ))
}
