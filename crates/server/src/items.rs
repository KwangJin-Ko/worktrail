//! Item storage and the `/api/v1/items` endpoints: CRUD, revisions, soft delete,
//! locked fields and pending narrative.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashSet;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, normalize_ts, now_ms, parse_date, parse_ts};
use workspace_core::{ENTRY_STATUSES, Facts, Kind, LOCKABLE_FIELDS, Link, Rel, Source, TASK_STATUSES};

/// Column list for loading an [`ItemRec`]; the item table must be aliased as `i`.
macro_rules! item_cols {
    () => {
        "i.pk, i.id, i.kind, i.title, i.body_md, i.search_extra, i.parent_id, i.start_at, i.end_at, \
         i.all_day, i.local_date, i.status, i.progress, i.project, i.props, i.facts, i.pending_md, \
         i.rendered_md, i.active_minutes, i.source, i.source_ref, i.locked_fields, i.sort_key, \
         i.created_at, i.updated_at, i.deleted_at, \
         (SELECT json_group_array(name) FROM (SELECT t.name AS name FROM item_tag it \
          JOIN tag t ON t.id = it.tag_id WHERE it.item_pk = i.pk ORDER BY t.name)) AS tags, \
         i.rendered_tags, i.work_state, i.work_state_at"
    };
}
pub(crate) use item_cols;

/// Same columns in the same order as [`item_cols`], but without reading the large ones
/// (`body_md`, `search_extra`, `facts`, `rendered_md`) from disk. For `lite=true` lists.
macro_rules! item_cols_lite {
    () => {
        "i.pk, i.id, i.kind, i.title, '' AS body_md, '' AS search_extra, i.parent_id, i.start_at, i.end_at, \
         i.all_day, i.local_date, i.status, i.progress, i.project, i.props, NULL AS facts, i.pending_md, \
         NULL AS rendered_md, i.active_minutes, i.source, i.source_ref, i.locked_fields, i.sort_key, \
         i.created_at, i.updated_at, i.deleted_at, \
         (SELECT json_group_array(name) FROM (SELECT t.name AS name FROM item_tag it \
          JOIN tag t ON t.id = it.tag_id WHERE it.item_pk = i.pk ORDER BY t.name)) AS tags, \
         NULL AS rendered_tags, i.work_state, i.work_state_at"
    };
}

pub(crate) use item_cols_lite;

/// One row of `item` in the shape of the contract's `Item`. JSON columns that the server
/// only passes through (`props`, `facts`) stay raw strings, so reads never parse and
/// re-serialise them.
#[derive(Clone, Debug, Serialize)]
pub struct ItemRec {
    #[serde(skip)]
    pub pk: i64,
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body_md: String,
    pub parent_id: Option<String>,
    pub start_at: Option<String>,
    pub end_at: Option<String>,
    pub all_day: bool,
    pub local_date: Option<String>,
    pub status: Option<String>,
    pub progress: Option<i64>,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub props: Box<RawValue>,
    pub facts: Option<Box<RawValue>>,
    pub pending_md: Option<String>,
    pub source: String,
    pub source_ref: Option<String>,
    pub locked_fields: Vec<String>,
    pub sort_key: Option<f64>,
    /// Progress state on the status board (`todo`, `doing`, `done`, `cancelled`); `None` =
    /// not on the board. For a task it always equals `status`.
    pub work_state: Option<String>,
    /// When `work_state` last changed.
    pub work_state_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    #[serde(skip)]
    pub search_extra: String,
    #[serde(skip)]
    pub rendered_md: Option<String>,
    #[serde(skip)]
    pub active_minutes: i64,
    /// Tags the fold has already put on this session entry (internal, see migration 0003).
    #[serde(skip)]
    pub rendered_tags: Vec<String>,
}

/// `Omit<Item, 'body_md' | 'facts'>` for search results.
#[derive(Serialize)]
pub struct ItemLite<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub title: &'a str,
    pub parent_id: &'a Option<String>,
    pub start_at: &'a Option<String>,
    pub end_at: &'a Option<String>,
    pub all_day: bool,
    pub local_date: &'a Option<String>,
    pub status: &'a Option<String>,
    pub progress: Option<i64>,
    pub project: &'a Option<String>,
    pub tags: &'a [String],
    pub props: &'a RawValue,
    pub pending_md: &'a Option<String>,
    pub source: &'a str,
    pub source_ref: &'a Option<String>,
    pub locked_fields: &'a [String],
    pub sort_key: Option<f64>,
    pub work_state: &'a Option<String>,
    pub work_state_at: &'a Option<String>,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub deleted_at: &'a Option<String>,
}

fn empty_props() -> Box<RawValue> {
    RawValue::from_string("{}".to_string()).expect("literal JSON")
}

fn raw_or(s: String, fallback: fn() -> Box<RawValue>) -> Box<RawValue> {
    RawValue::from_string(s).unwrap_or_else(|_| fallback())
}

impl<'r> sqlx::FromRow<'r, SqliteRow> for ItemRec {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let facts: Option<String> = row.try_get(15)?;
        let locked: String = row.try_get(21)?;
        let tags: Option<String> = row.try_get(26)?;
        let rendered_tags: Option<String> = row.try_get(27)?;
        Ok(ItemRec {
            pk: row.try_get(0)?,
            id: row.try_get(1)?,
            kind: row.try_get(2)?,
            title: row.try_get(3)?,
            body_md: row.try_get(4)?,
            search_extra: row.try_get(5)?,
            parent_id: row.try_get(6)?,
            start_at: row.try_get(7)?,
            end_at: row.try_get(8)?,
            all_day: row.try_get::<i64, _>(9)? != 0,
            local_date: row.try_get(10)?,
            status: row.try_get(11)?,
            progress: row.try_get(12)?,
            project: row.try_get(13)?,
            props: raw_or(row.try_get(14)?, empty_props),
            facts: facts.and_then(|f| RawValue::from_string(f).ok()),
            pending_md: row.try_get(16)?,
            rendered_md: row.try_get(17)?,
            active_minutes: row.try_get(18)?,
            source: row.try_get(19)?,
            source_ref: row.try_get(20)?,
            locked_fields: serde_json::from_str(&locked).unwrap_or_default(),
            sort_key: row.try_get(22)?,
            created_at: row.try_get(23)?,
            updated_at: row.try_get(24)?,
            deleted_at: row.try_get(25)?,
            tags: tags.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            rendered_tags: rendered_tags.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            work_state: row.try_get(28)?,
            work_state_at: row.try_get(29)?,
        })
    }
}

impl ItemRec {
    pub fn blank(kind: Kind) -> ItemRec {
        ItemRec {
            pk: 0,
            id: workspace_core::new_id(),
            kind: kind.as_str().to_string(),
            title: String::new(),
            body_md: String::new(),
            parent_id: None,
            start_at: None,
            end_at: None,
            all_day: false,
            local_date: None,
            status: None,
            progress: None,
            project: None,
            tags: Vec::new(),
            props: empty_props(),
            facts: None,
            pending_md: None,
            source: Source::Manual.as_str().to_string(),
            source_ref: None,
            locked_fields: Vec::new(),
            sort_key: None,
            work_state: None,
            work_state_at: None,
            created_at: String::new(),
            updated_at: String::new(),
            deleted_at: None,
            search_extra: String::new(),
            rendered_md: None,
            active_minutes: 0,
            rendered_tags: Vec::new(),
        }
    }

    pub fn lite(&self) -> ItemLite<'_> {
        ItemLite {
            id: &self.id,
            kind: &self.kind,
            title: &self.title,
            parent_id: &self.parent_id,
            start_at: &self.start_at,
            end_at: &self.end_at,
            all_day: self.all_day,
            local_date: &self.local_date,
            status: &self.status,
            progress: self.progress,
            project: &self.project,
            tags: &self.tags,
            props: &self.props,
            pending_md: &self.pending_md,
            source: &self.source,
            source_ref: &self.source_ref,
            locked_fields: &self.locked_fields,
            sort_key: self.sort_key,
            work_state: &self.work_state,
            work_state_at: &self.work_state_at,
            created_at: &self.created_at,
            updated_at: &self.updated_at,
            deleted_at: &self.deleted_at,
        }
    }

    pub fn facts_typed(&self) -> Option<Facts> {
        self.facts.as_ref().and_then(|f| serde_json::from_str(f.get()).ok())
    }

    /// Recompute the derived columns `search_extra` and `active_minutes`.
    pub fn refresh_derived(&mut self) {
        let facts = self.facts_typed();
        let mut extra = String::new();
        if let Some(p) = &self.project {
            extra.push_str(p);
            extra.push('\n');
        }
        for t in &self.tags {
            extra.push_str(t);
            extra.push('\n');
        }
        if let Some(f) = &facts {
            extra.push_str(&workspace_core::session_fold::facts_search_text(f));
        }
        self.search_extra = extra.trim_end().to_string();
        self.active_minutes = match (&facts, self.kind.as_str()) {
            (Some(f), _) => f.active_minutes,
            (None, "entry") => match (
                self.start_at.as_deref().and_then(parse_ts),
                self.end_at.as_deref().and_then(parse_ts),
            ) {
                (Some(s), Some(e)) if e > s => (e - s + 30_000) / 60_000,
                _ => 0,
            },
            _ => 0,
        };
    }
}

/// A timestamp for `updated_at` that is strictly later than `prev`, so `If-Match` always
/// notices an intervening write even within the same millisecond.
pub fn next_stamp(prev: Option<&str>) -> String {
    let now = now_ms();
    match prev.and_then(parse_ts) {
        Some(p) if p >= now => fmt_ts(p + 1),
        _ => fmt_ts(now),
    }
}

// ---------------------------------------------------------------------------------------
// Storage helpers (all take the connection of the current transaction)
// ---------------------------------------------------------------------------------------

pub async fn load_by_id(conn: &mut SqliteConnection, id: &str) -> Result<Option<ItemRec>, sqlx::Error> {
    sqlx::query_as::<_, ItemRec>(concat!("SELECT ", item_cols!(), " FROM item i WHERE i.id = ?1"))
        .bind(id)
        .fetch_optional(conn)
        .await
}

pub async fn load_by_source_ref(conn: &mut SqliteConnection, source: &str, source_ref: &str) -> Result<Option<ItemRec>, sqlx::Error> {
    sqlx::query_as::<_, ItemRec>(concat!(
        "SELECT ",
        item_cols!(),
        " FROM item i WHERE i.source = ?1 AND i.source_ref = ?2"
    ))
    .bind(source)
    .bind(source_ref)
    .fetch_optional(conn)
    .await
}

/// Replace the tag set of an item, creating missing tags.
pub async fn set_tags(conn: &mut SqliteConnection, pk: i64, tags: &[String]) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM item_tag WHERE item_pk = ?1")
        .bind(pk)
        .execute(&mut *conn)
        .await?;
    for tag in tags {
        sqlx::query("INSERT OR IGNORE INTO tag (name) VALUES (?1)")
            .bind(tag)
            .execute(&mut *conn)
            .await?;
        sqlx::query("INSERT OR IGNORE INTO item_tag (item_pk, tag_id) SELECT ?1, id FROM tag WHERE name = ?2")
            .bind(pk)
            .bind(tag)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Stored form of `rendered_tags`: only session entries have one.
fn rendered_tags_column(rec: &ItemRec) -> Option<String> {
    (rec.source == Source::ClaudeCode.as_str()).then(|| serde_json::to_string(&rec.rendered_tags).unwrap_or_else(|_| "[]".into()))
}

/// Insert a new item (derived columns are refreshed first). Sets `rec.pk`.
pub async fn insert_item(conn: &mut SqliteConnection, rec: &mut ItemRec) -> Result<(), sqlx::Error> {
    rec.refresh_derived();
    let res = sqlx::query(
        "INSERT INTO item (id, kind, title, body_md, search_extra, parent_id, start_at, end_at, all_day, local_date, \
         status, progress, project, props, facts, pending_md, rendered_md, active_minutes, source, source_ref, \
         locked_fields, sort_key, created_at, updated_at, deleted_at, rendered_tags, work_state, work_state_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
    )
    .bind(&rec.id)
    .bind(&rec.kind)
    .bind(&rec.title)
    .bind(&rec.body_md)
    .bind(&rec.search_extra)
    .bind(&rec.parent_id)
    .bind(&rec.start_at)
    .bind(&rec.end_at)
    .bind(rec.all_day as i64)
    .bind(&rec.local_date)
    .bind(&rec.status)
    .bind(rec.progress)
    .bind(&rec.project)
    .bind(rec.props.get())
    .bind(rec.facts.as_ref().map(|f| f.get()))
    .bind(&rec.pending_md)
    .bind(&rec.rendered_md)
    .bind(rec.active_minutes)
    .bind(&rec.source)
    .bind(&rec.source_ref)
    .bind(serde_json::to_string(&rec.locked_fields).unwrap_or_else(|_| "[]".into()))
    .bind(rec.sort_key)
    .bind(&rec.created_at)
    .bind(&rec.updated_at)
    .bind(&rec.deleted_at)
    .bind(rendered_tags_column(rec))
    .bind(&rec.work_state)
    .bind(&rec.work_state_at)
    .execute(&mut *conn)
    .await?;
    rec.pk = res.last_insert_rowid();
    if !rec.tags.is_empty() {
        set_tags(conn, rec.pk, &rec.tags).await?;
    }
    Ok(())
}

/// Write all mutable columns of an existing item (derived columns are refreshed first).
pub async fn update_item(conn: &mut SqliteConnection, rec: &mut ItemRec, tags_changed: bool) -> Result<(), sqlx::Error> {
    rec.refresh_derived();
    sqlx::query(
        "UPDATE item SET title = ?2, body_md = ?3, search_extra = ?4, parent_id = ?5, start_at = ?6, end_at = ?7, \
         all_day = ?8, local_date = ?9, status = ?10, progress = ?11, project = ?12, props = ?13, facts = ?14, \
         pending_md = ?15, rendered_md = ?16, active_minutes = ?17, locked_fields = ?18, sort_key = ?19, \
         updated_at = ?20, deleted_at = ?21, rendered_tags = ?22, work_state = ?23, work_state_at = ?24 WHERE pk = ?1",
    )
    .bind(rec.pk)
    .bind(&rec.title)
    .bind(&rec.body_md)
    .bind(&rec.search_extra)
    .bind(&rec.parent_id)
    .bind(&rec.start_at)
    .bind(&rec.end_at)
    .bind(rec.all_day as i64)
    .bind(&rec.local_date)
    .bind(&rec.status)
    .bind(rec.progress)
    .bind(&rec.project)
    .bind(rec.props.get())
    .bind(rec.facts.as_ref().map(|f| f.get()))
    .bind(&rec.pending_md)
    .bind(&rec.rendered_md)
    .bind(rec.active_minutes)
    .bind(serde_json::to_string(&rec.locked_fields).unwrap_or_else(|_| "[]".into()))
    .bind(rec.sort_key)
    .bind(&rec.updated_at)
    .bind(&rec.deleted_at)
    .bind(rendered_tags_column(rec))
    .bind(&rec.work_state)
    .bind(&rec.work_state_at)
    .execute(&mut *conn)
    .await?;
    if tags_changed {
        set_tags(conn, rec.pk, &rec.tags).await?;
    }
    Ok(())
}

/// Append the state of an item BEFORE a change to its history.
pub async fn write_rev(conn: &mut SqliteConnection, old: &ItemRec, actor: &str, at: &str) -> Result<(), sqlx::Error> {
    let snapshot = serde_json::to_string(old).unwrap_or_else(|_| "{}".into());
    sqlx::query("INSERT INTO item_rev (item_pk, rev_at, actor, snapshot) VALUES (?1, ?2, ?3, ?4)")
        .bind(old.pk)
        .bind(at)
        .bind(actor)
        .bind(snapshot)
        .execute(conn)
        .await?;
    Ok(())
}

/// `[[target]]` and `[[target|label]]` references in a Markdown body.
pub fn wiki_links(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else { break };
        let inner = &after[..close];
        if !inner.contains('\n') && !inner.contains("[[") {
            let target = inner.split('|').next().unwrap_or("").trim();
            if !target.is_empty() && !out.iter().any(|t| t == target) {
                out.push(target.to_string());
            }
            rest = &after[close + 2..];
        } else {
            rest = after;
        }
    }
    out
}

/// A body in which every `[[old]]`, `[[old|label]]` and `[[old#heading]]` names `new` instead;
/// `None` when nothing in it names `old`. Code (fenced blocks and `inline spans`) is left alone.
/// `elsewhere`: link targets (as [`wiki_links`] gives them, NFC) that lead to another item
/// although they begin with `old` and a '#' ("회의 #2" when "회의" is renamed); they stay.
pub fn retarget_wiki_links(body: &str, old: &str, new: &str, elsewhere: &HashSet<String>) -> Option<String> {
    let old = nfc_string(old.trim());
    if old.is_empty() || !body.contains("[[") {
        return None;
    }
    let mut out = String::with_capacity(body.len() + 16);
    let mut changed = false;
    let mut fence: Option<(char, usize)> = None;
    for line in body.split_inclusive('\n') {
        let lead = line.trim_start();
        let mark = lead.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = mark.map_or(0, |m| lead.chars().take_while(|c| *c == m).count());
        if let Some((m, n)) = fence {
            if mark == Some(m) && run >= n && lead[run..].trim().is_empty() {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if run >= 3 && line.len() - lead.len() <= 3 {
            fence = mark.map(|m| (m, run));
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        let mut in_code = false;
        loop {
            let tick = rest.find('`');
            let open = if in_code { None } else { rest.find("[[") };
            match (open, tick) {
                (Some(o), t) if t.is_none_or(|t| o < t) => {
                    let after = &rest[o + 2..];
                    let inner = after.find("]]").map(|c| &after[..c]).filter(|i| !i.contains("[["));
                    let Some(inner) = inner else {
                        out.push_str(&rest[..o + 2]);
                        rest = after;
                        continue;
                    };
                    let (target, label) = inner.split_once('|').map_or((inner, None), |(t, l)| (t, Some(l)));
                    let whole = nfc_string(target.trim());
                    // The title part ends at a '#', and a title may hold one itself ("회의 #2#머리").
                    let heading = target
                        .match_indices('#')
                        .find(|(i, _)| nfc_string(target[..*i].trim()) == old)
                        .map(|(i, _)| &target[i + 1..])
                        .filter(|_| !elsewhere.contains(&whole));
                    out.push_str(&rest[..o]);
                    if whole == old || heading.is_some() {
                        out.push_str("[[");
                        out.push_str(new);
                        if whole != old
                            && let Some(h) = heading
                        {
                            out.push('#');
                            out.push_str(h);
                        }
                        if let Some(l) = label {
                            out.push('|');
                            out.push_str(l);
                        }
                        out.push_str("]]");
                        changed = true;
                    } else {
                        out.push_str(&rest[o..o + 2 + inner.len() + 2]);
                    }
                    rest = &after[inner.len() + 2..];
                }
                (_, Some(t)) => {
                    out.push_str(&rest[..=t]);
                    rest = &rest[t + 1..];
                    in_code = !in_code;
                }
                _ => {
                    out.push_str(rest);
                    break;
                }
            }
        }
    }
    changed.then_some(out)
}

/// A document got a new title: the documents that link to it by its old title follow, so
/// `[[old title]]` in them becomes `[[new title]]`. Only links that led to this document
/// change (another item of the old title keeps its links).
async fn follow_rename(conn: &mut SqliteConnection, renamed: &ItemRec, old_title: &str, actor: &str) -> ApiResult<()> {
    let new_title = renamed.title.trim();
    // A title that cannot be written inside [[...]] is not written there.
    if new_title.is_empty() || ["|", "[[", "]]", "\n"].iter().any(|x| new_title.contains(x)) {
        return Ok(());
    }
    let mut sources: Vec<String> = sqlx::query_scalar("SELECT src FROM link WHERE dst = ?1 AND rel = 'mentions'")
        .bind(&renamed.id)
        .fetch_all(&mut *conn)
        .await?;
    // A link written before its document existed was never recorded. When no other item
    // carries the old title, every [[old title]] can only have meant this document.
    let old_nfc = nfc_string(old_title.trim());
    let namesake: Option<String> = sqlx::query_scalar(RESOLVE_TITLE_SQL)
        .bind(&old_nfc)
        .fetch_optional(&mut *conn)
        .await?;
    if namesake.is_none() && !old_nfc.is_empty() {
        let more: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM item WHERE id <> ?1 AND deleted_at IS NULL AND instr(body_md, '[[') > 0 AND instr(body_md, ?2) > 0",
        )
        .bind(&renamed.id)
        .bind(&old_nfc)
        .fetch_all(&mut *conn)
        .await?;
        for id in more {
            if !sources.contains(&id) {
                sources.push(id);
            }
        }
    }
    for src in sources {
        let Some(before) = load_by_id(conn, &src).await? else { continue };
        let mut elsewhere: HashSet<String> = HashSet::new();
        for target in wiki_links(&before.body_md) {
            let whole = nfc_string(&target);
            if whole != old_nfc && whole.contains('#') && leads_elsewhere(conn, &whole, &old_nfc, &renamed.id).await? {
                elsewhere.insert(whole);
            }
        }
        let Some(body) = retarget_wiki_links(&before.body_md, old_title, new_title, &elsewhere) else {
            continue;
        };
        let mut after = before.clone();
        after.body_md = body;
        after.updated_at = next_stamp(Some(&before.updated_at));
        write_rev(conn, &before, actor, &after.updated_at).await?;
        update_item(conn, &mut after, false).await?;
        sync_mentions(conn, &after).await?;
    }
    Ok(())
}

/// The body of `renamed` with its links to its own old title following the new one; `None` when
/// it has none (or the new title cannot stand in a link).
async fn retarget_own_links(conn: &mut SqliteConnection, renamed: &ItemRec, old_title: &str) -> Result<Option<String>, sqlx::Error> {
    let new_title = renamed.title.trim();
    if new_title.is_empty() || ["|", "[[", "]]", "\n"].iter().any(|x| new_title.contains(x)) {
        return Ok(None);
    }
    let old_nfc = nfc_string(old_title.trim());
    let mut elsewhere: HashSet<String> = HashSet::new();
    for target in wiki_links(&renamed.body_md) {
        let whole = nfc_string(&target);
        if whole != old_nfc && whole.contains('#') && leads_elsewhere(conn, &whole, &old_nfc, &renamed.id).await? {
            elsewhere.insert(whole);
        }
    }
    Ok(retarget_wiki_links(&renamed.body_md, old_title, new_title, &elsewhere))
}

/// Whether a link target that begins with `old` and a '#' leads to another item than `renamed`:
/// resolved as [`sync_mentions`] resolves it, the whole target first and then the longest title
/// cut at a '#', every reading that is tried before `old` itself ("회의 #2#머리" is a heading of
/// "회의 #2" when that exists, and of "회의" only when it does not).
async fn leads_elsewhere(conn: &mut SqliteConnection, target: &str, old: &str, renamed: &str) -> Result<bool, sqlx::Error> {
    let Some(at) = target
        .match_indices('#')
        .map(|(i, _)| i)
        .find(|i| nfc_string(target[..*i].trim()) == old)
    else {
        return Ok(false);
    };
    let mut titles: Vec<&str> = vec![target.trim()];
    titles.extend(
        target
            .match_indices('#')
            .map(|(i, _)| i)
            .filter(|i| *i > at)
            .map(|i| target[..i].trim()),
    );
    for title in titles {
        let found: Option<String> = sqlx::query_scalar(RESOLVE_TITLE_SQL).bind(title).fetch_optional(&mut *conn).await?;
        if found.is_some_and(|id| id != renamed) {
            return Ok(true);
        }
    }
    let by_id_or_code: Option<String> =
        sqlx::query_scalar("SELECT id FROM item WHERE deleted_at IS NULL AND (id = ?1 OR json_extract(props, '$.code') = ?1) LIMIT 1")
            .bind(target.trim())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(by_id_or_code.is_some_and(|id| id != renamed))
}

/// Resolve a `[[target]]` reference by exact title: pages win over other kinds, then the
/// oldest item. Answered by the partial index `item_title`.
pub const RESOLVE_TITLE_SQL: &str =
    "SELECT id FROM item WHERE title = ?1 AND deleted_at IS NULL ORDER BY (kind = 'page') DESC, created_at LIMIT 1";

/// Re-derive `mentions` links from the `[[...]]` references of a body. A reference is an
/// item id or an exact title (pages win over other kinds). Unresolved references are skipped.
pub async fn sync_mentions(conn: &mut SqliteConnection, rec: &ItemRec) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM link WHERE src = ?1 AND rel = 'mentions'")
        .bind(&rec.id)
        .execute(&mut *conn)
        .await?;
    for target in wiki_links(&rec.body_md) {
        let target = nfc_string(&target);
        // Two indexed lookups (id, then title) instead of one `id = ? OR title = ?` query,
        // which SQLite answers with a scan.
        let mut found: Option<String> = sqlx::query_scalar("SELECT id FROM item WHERE id = ?1 AND deleted_at IS NULL")
            .bind(&target)
            .fetch_optional(&mut *conn)
            .await?;
        if found.is_none() {
            found = sqlx::query_scalar(RESOLVE_TITLE_SQL)
                .bind(&target)
                .fetch_optional(&mut *conn)
                .await?;
        }
        // A number: `[[CC-12]]` (the session's latest entry) or a document number.
        if found.is_none() {
            found = sqlx::query_scalar(
                "SELECT id FROM item WHERE json_extract(props, '$.code') = ?1 AND deleted_at IS NULL \
                 ORDER BY COALESCE(start_at, created_at) DESC LIMIT 1",
            )
            .bind(&target)
            .fetch_optional(&mut *conn)
            .await?;
        }
        // `[[제목#제목 줄]]` points at a heading of the document `제목`. A title may hold a
        // '#' itself, so every '#' is tried as the end of the title, the longest title first:
        // with "회의" and "회의 #2" both there, "회의 #2#머리" is a heading of "회의 #2".
        if found.is_none() {
            let cuts: Vec<usize> = target.match_indices('#').map(|(i, _)| i).collect();
            for at in cuts.into_iter().rev() {
                let title = target[..at].trim();
                if title.is_empty() {
                    continue;
                }
                found = sqlx::query_scalar(RESOLVE_TITLE_SQL).bind(title).fetch_optional(&mut *conn).await?;
                if found.is_some() {
                    break;
                }
            }
        }
        if let Some(dst) = found
            && dst != rec.id
        {
            sqlx::query("INSERT OR IGNORE INTO link (src, dst, rel) VALUES (?1, ?2, 'mentions')")
                .bind(&rec.id)
                .bind(dst)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Applying user input
// ---------------------------------------------------------------------------------------

/// Normalise a tag list: trim, drop a leading `#`, NFC, remove empties and duplicates, sort.
pub fn clean_tags<'a>(raw: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in raw {
        let t = nfc_string(t.trim().trim_start_matches('#').trim());
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out.sort();
    out
}

fn opt_string(map: &Map<String, Value>, key: &str) -> ApiResult<Option<Option<String>>> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(ApiError::validation(format!("{key}: 문자열 또는 null 이어야 합니다."))),
    }
}

fn set<T: PartialEq>(slot: &mut T, value: T, name: &'static str, changed: &mut Vec<&'static str>) {
    if *slot != value {
        *slot = value;
        changed.push(name);
    }
}

/// Valid `work_state` values (the columns of the status board).
pub const WORK_STATES: [&str; 6] = TASK_STATUSES;

/// Keep a task's `work_state` equal to its `status`, and `work_state_at` in step with
/// `work_state`: `at` when the state is not what it was `before`, nothing without a state.
fn stamp_work_state(rec: &mut ItemRec, before: Option<&str>, at: &str) {
    if rec.kind == "task" {
        rec.work_state = rec.status.clone().filter(|s| WORK_STATES.contains(&s.as_str()));
    }
    if rec.work_state.is_none() {
        rec.work_state_at = None;
    } else if rec.work_state.as_deref() != before || rec.work_state_at.is_none() {
        rec.work_state_at = Some(at.to_string());
    }
}

fn valid_status(kind: &str, status: &str) -> bool {
    match kind {
        "task" => TASK_STATUSES.contains(&status),
        "entry" => ENTRY_STATUSES.contains(&status),
        _ => status.chars().count() <= 40,
    }
}

/// Apply the editable fields present in `map` to `rec`. Returns the names of fields whose
/// value actually changed. Read-only fields (`id`, `facts`, `source_ref`, timestamps) are
/// ignored so a client may send a whole Item back.
pub fn apply_fields(rec: &mut ItemRec, map: &Map<String, Value>, creating: bool) -> ApiResult<Vec<&'static str>> {
    let mut changed: Vec<&'static str> = Vec::new();

    if !creating
        && let Some(k) = map.get("kind")
        && k.as_str() != Some(rec.kind.as_str())
    {
        return Err(ApiError::validation("kind 는 바꿀 수 없습니다."));
    }
    if let Some(v) = opt_string(map, "title")? {
        let v = nfc_string(v.as_deref().unwrap_or("").trim());
        if v.chars().count() > 500 {
            return Err(ApiError::validation("title: 500자를 넘을 수 없습니다."));
        }
        set(&mut rec.title, v, "title", &mut changed);
    }
    if let Some(v) = opt_string(map, "body_md")? {
        set(&mut rec.body_md, nfc_string(v.as_deref().unwrap_or("")), "body_md", &mut changed);
    }
    if let Some(v) = opt_string(map, "parent_id")? {
        set(&mut rec.parent_id, v.filter(|s| !s.is_empty()), "parent_id", &mut changed);
    }
    for (key, name) in [("start_at", "start_at"), ("end_at", "end_at")] {
        if let Some(v) = opt_string(map, key)? {
            let v = match v.filter(|s| !s.trim().is_empty()) {
                Some(s) => Some(normalize_ts(&s).ok_or_else(|| ApiError::validation(format!("{key}: RFC 3339 시각이어야 합니다.")))?),
                None => None,
            };
            let slot = if key == "start_at" { &mut rec.start_at } else { &mut rec.end_at };
            set(slot, v, name, &mut changed);
        }
    }
    if let (Some(s), Some(e)) = (&rec.start_at, &rec.end_at)
        && e < s
    {
        return Err(ApiError::validation("end_at 이 start_at 보다 빠릅니다."));
    }
    match map.get("all_day") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(b)) => set(&mut rec.all_day, *b, "all_day", &mut changed),
        Some(_) => return Err(ApiError::validation("all_day: true/false 여야 합니다.")),
    }
    if let Some(v) = opt_string(map, "local_date")? {
        let v = match v.filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(
                parse_date(&s)
                    .ok_or_else(|| ApiError::validation("local_date: YYYY-MM-DD 여야 합니다."))?
                    .to_string(),
            ),
            None => None,
        };
        set(&mut rec.local_date, v, "local_date", &mut changed);
    }
    if let Some(v) = opt_string(map, "status")? {
        let v = v.filter(|s| !s.is_empty());
        if let Some(s) = &v
            && !valid_status(&rec.kind, s)
        {
            return Err(ApiError::validation(format!(
                "status: {} 항목에 쓸 수 없는 값입니다: {s}",
                rec.kind
            )));
        }
        set(&mut rec.status, v, "status", &mut changed);
    }
    if let Some(v) = opt_string(map, "work_state")? {
        let v = v.filter(|s| !s.is_empty());
        if let Some(s) = &v
            && !WORK_STATES.contains(&s.as_str())
        {
            return Err(ApiError::validation(format!(
                "work_state: planning, todo, doing, ops, done, cancelled 중 하나이거나 null 이어야 합니다: {s}"
            )));
        }
        if rec.kind == "task" {
            // A task's state is its status: either field sets both.
            if map.contains_key("status") && rec.status != v {
                return Err(ApiError::validation("태스크의 status 와 work_state 는 같은 값이어야 합니다."));
            }
            set(&mut rec.status, v.clone(), "status", &mut changed);
        }
        set(&mut rec.work_state, v, "work_state", &mut changed);
    }
    if rec.kind == "task" && rec.work_state != rec.status {
        let status = rec.status.clone().filter(|s| WORK_STATES.contains(&s.as_str()));
        set(&mut rec.work_state, status, "work_state", &mut changed);
    }
    match map.get("progress") {
        None => {}
        Some(Value::Null) => set(&mut rec.progress, None, "progress", &mut changed),
        Some(Value::Number(n)) => {
            let p = n.as_f64().map(|f| f.round() as i64).unwrap_or(-1);
            if !(0..=100).contains(&p) {
                return Err(ApiError::validation("progress: 0에서 100 사이여야 합니다."));
            }
            set(&mut rec.progress, Some(p), "progress", &mut changed);
        }
        Some(_) => return Err(ApiError::validation("progress: 숫자여야 합니다.")),
    }
    if let Some(v) = opt_string(map, "project")? {
        let v = v.map(|s| nfc_string(s.trim())).filter(|s| !s.is_empty());
        set(&mut rec.project, v, "project", &mut changed);
    }
    match map.get("tags") {
        None => {}
        Some(Value::Null) => set(&mut rec.tags, Vec::new(), "tags", &mut changed),
        Some(Value::Array(items)) => {
            if items.iter().any(|v| !v.is_string()) {
                return Err(ApiError::validation("tags: 문자열 배열이어야 합니다."));
            }
            let tags = clean_tags(items.iter().filter_map(Value::as_str));
            set(&mut rec.tags, tags, "tags", &mut changed);
        }
        Some(_) => return Err(ApiError::validation("tags: 문자열 배열이어야 합니다.")),
    }
    match map.get("props") {
        None => {}
        Some(v @ (Value::Object(_) | Value::Null)) => {
            let new = if v.is_null() { json!({}) } else { v.clone() };
            let old: Value = serde_json::from_str(rec.props.get()).unwrap_or(Value::Null);
            if old != new {
                rec.props = RawValue::from_string(new.to_string())?;
                changed.push("props");
            }
        }
        Some(_) => return Err(ApiError::validation("props: 객체여야 합니다.")),
    }
    match map.get("sort_key") {
        None => {}
        Some(Value::Null) => set(&mut rec.sort_key, None, "sort_key", &mut changed),
        Some(Value::Number(n)) => set(&mut rec.sort_key, n.as_f64(), "sort_key", &mut changed),
        Some(_) => return Err(ApiError::validation("sort_key: 숫자여야 합니다.")),
    }
    if let Some(v) = opt_string(map, "pending_md")? {
        set(&mut rec.pending_md, v.filter(|s| !s.is_empty()), "pending_md", &mut changed);
    }
    if creating {
        if let Some(v) = opt_string(map, "source")?.flatten() {
            let source = Source::parse(&v).ok_or_else(|| ApiError::validation(format!("source: 알 수 없는 값입니다: {v}")))?;
            // `claude_code` entries are owned by the ingest (they need a `source_ref` and
            // stored events to be re-folded from); they cannot be made by hand.
            if source == Source::ClaudeCode {
                return Err(ApiError::validation("source: claude_code 항목은 수집(ingest)으로만 만들어집니다."));
            }
            rec.source = source.as_str().to_string();
        }
    } else {
        match map.get("locked_fields") {
            None | Some(Value::Null) => {}
            Some(Value::Array(items)) => {
                let mut locked: Vec<String> = Vec::new();
                for v in items {
                    match v.as_str() {
                        Some(name) if LOCKABLE_FIELDS.contains(&name) => {
                            if !locked.iter().any(|l| l == name) {
                                locked.push(name.to_string());
                            }
                        }
                        _ => {
                            return Err(ApiError::validation("locked_fields: 잠글 수 있는 필드 이름만 쓸 수 있습니다."));
                        }
                    }
                }
                set(&mut rec.locked_fields, locked, "locked_fields", &mut changed);
            }
            Some(_) => {
                return Err(ApiError::validation("locked_fields: 문자열 배열이어야 합니다."));
            }
        }
    }
    Ok(changed)
}

async fn check_parent(conn: &mut SqliteConnection, rec: &ItemRec) -> ApiResult<()> {
    let Some(parent) = &rec.parent_id else {
        return Ok(());
    };
    if *parent == rec.id {
        return Err(ApiError::Cycle("항목을 자기 자신 아래에 둘 수 없습니다.".into()));
    }
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM item WHERE id = ?1 AND deleted_at IS NULL")
        .bind(parent)
        .fetch_optional(&mut *conn)
        .await?;
    if exists.is_none() {
        return Err(ApiError::validation("parent_id: 그런 항목이 없습니다."));
    }
    let cycle: Option<i64> = sqlx::query_scalar(
        "WITH RECURSIVE anc (id) AS (SELECT ?1 UNION SELECT i.parent_id FROM item i JOIN anc ON i.id = anc.id \
         WHERE i.parent_id IS NOT NULL) SELECT 1 FROM anc WHERE id = ?2 LIMIT 1",
    )
    .bind(parent)
    .bind(&rec.id)
    .fetch_optional(&mut *conn)
    .await?;
    if cycle.is_some() {
        return Err(ApiError::Cycle("항목을 자기 하위 항목 아래로 옮길 수 없습니다.".into()));
    }
    Ok(())
}

/// Create an item from a JSON object (the body of `POST /items`).
pub async fn create_item_tx(conn: &mut SqliteConnection, cfg: &Config, map: &Map<String, Value>) -> ApiResult<ItemRec> {
    let kind = map
        .get("kind")
        .and_then(Value::as_str)
        .and_then(Kind::parse)
        .ok_or_else(|| ApiError::validation("kind: page, task, block, entry, day 중 하나여야 합니다."))?;
    let mut rec = ItemRec::blank(kind);
    apply_fields(&mut rec, map, true)?;
    check_parent(conn, &rec).await?;

    if kind == Kind::Task {
        rec.status.get_or_insert_with(|| "todo".to_string());
        rec.progress.get_or_insert(0);
    }
    if kind == Kind::Page && !map.contains_key("start_at") {
        default_page_start(&mut rec, cfg, now_ms());
    }
    if rec.local_date.is_none() {
        rec.local_date = match (&rec.start_at, kind) {
            (Some(s), _) => parse_ts(s).map(|ms| cfg.local_date(ms)),
            (None, Kind::Entry | Kind::Day) => Some(cfg.today()),
            _ => None,
        };
    }
    if kind == Kind::Day
        && let Some(date) = &rec.local_date
    {
        let existing = sqlx::query_as::<_, ItemRec>(concat!(
            "SELECT ",
            item_cols!(),
            " FROM item i WHERE i.kind = 'day' AND i.local_date = ?1 AND i.deleted_at IS NULL"
        ))
        .bind(date)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(cur) = existing {
            return Err(ApiError::Conflict(
                "이 날짜의 메모가 이미 있습니다.".into(),
                Some(serde_json::to_value(&cur)?),
            ));
        }
    }
    let now = fmt_ts(now_ms());
    stamp_work_state(&mut rec, None, &now);
    rec.created_at = now.clone();
    rec.updated_at = now;
    if kind == Kind::Page {
        clean_page_code(&mut rec, None)?;
    }
    insert_item(conn, &mut rec).await?;
    if !rec.body_md.is_empty() {
        sync_mentions(conn, &rec).await?;
    }
    if kind == Kind::Page
        && let Some(parent) = rec.parent_id.clone()
    {
        crate::codes::recode_below(conn, &parent).await?;
        rec = load_by_id(conn, &rec.id).await?.ok_or(ApiError::NotFound)?;
    }
    Ok(rec)
}

/// A new document's period starts on the owner's local calendar date (in `cfg.tz`, not UTC
/// and not the journal day), at 00:00 like a start the owner picks in the 기간 box; the end
/// is left open. Nothing is set when the caller's end is before that day.
fn default_page_start(rec: &mut ItemRec, cfg: &Config, now: i64) {
    let today = workspace_core::time::local_date_of(now, &cfg.tz, 0);
    let Some(start) = workspace_core::time::local_time_ms(&today, 0, 0, &cfg.tz) else {
        return;
    };
    if rec.end_at.as_deref().and_then(parse_ts).is_some_and(|end| end < start) {
        return;
    }
    rec.start_at = Some(fmt_ts(start));
    rec.all_day = true;
    // Filed under the day the owner sees in the box: 00:00 falls before the journal-day
    // boundary, so `cfg.local_date` of the start would be the day before.
    rec.local_date.get_or_insert(today);
}

/// The document number in `props.code`: the owner writes it on a top-level document only
/// (there it is cleaned); everywhere else the stored one stays, whatever the caller sent.
fn clean_page_code(rec: &mut ItemRec, old: Option<&ItemRec>) -> ApiResult<()> {
    let mut props: Value = serde_json::from_str(rec.props.get()).unwrap_or_else(|_| json!({}));
    let Some(map) = props.as_object_mut() else {
        return Ok(());
    };
    let before = map.get(crate::codes::CODE_KEY).cloned();
    let top_level_page = rec.kind == "page" && rec.parent_id.is_none();
    let sent = map.get(crate::codes::CODE_KEY).cloned();
    let kept = old.and_then(|o| crate::codes::code_of(o.props.get()));
    let code = match (top_level_page, sent) {
        (true, Some(Value::String(s))) => crate::codes::clean_prefix(&s).map_err(ApiError::validation)?,
        (true, Some(Value::Null)) => None,
        _ => kept,
    };
    match code {
        Some(c) => map.insert(crate::codes::CODE_KEY.to_string(), Value::String(c)),
        None => map.remove(crate::codes::CODE_KEY),
    };
    // A document below another may carry a word of its own instead of a number
    // (`code_tag`): cleaned when sent, kept when left out, gone at the top level.
    let tag_before = map.get(crate::codes::TAG_KEY).cloned();
    let tag = match (rec.kind == "page" && rec.parent_id.is_some(), tag_before.clone()) {
        (false, _) => None,
        (true, Some(Value::String(s))) => crate::codes::clean_tag(&s).map_err(ApiError::validation)?,
        (true, Some(_)) => None,
        (true, None) => old.and_then(|o| crate::codes::tag_of(o.props.get())),
    };
    match tag {
        Some(t) => map.insert(crate::codes::TAG_KEY.to_string(), Value::String(t)),
        None => map.remove(crate::codes::TAG_KEY),
    };
    if map.get(crate::codes::TAG_KEY) != tag_before.as_ref()
        || map.get(crate::codes::CODE_KEY) != before.as_ref()
        || before.as_ref().is_some_and(Value::is_null)
    {
        rec.props = RawValue::from_string(props.to_string())?;
    }
    Ok(())
}

/// Apply a partial update (the body of `PATCH /items/{id}`) as the given actor.
/// Writes a revision first, locks edited fields of auto entries, keeps `local_date` in step
/// with `start_at`.
pub async fn patch_item_tx(
    conn: &mut SqliteConnection,
    cfg: &Config,
    id: &str,
    map: &Map<String, Value>,
    if_match: Option<&str>,
    actor: &str,
) -> ApiResult<ItemRec> {
    let old = load_by_id(conn, id)
        .await?
        .filter(|r| r.deleted_at.is_none())
        .ok_or(ApiError::NotFound)?;
    let auto = old.source == Source::ClaudeCode.as_str();
    if let Some(expected) = if_match
        && expected != old.updated_at
        && !(auto && only_hook_wrote_since(conn, &old, map, expected).await?)
    {
        return Err(ApiError::Conflict(
            "다른 곳에서 먼저 수정되었습니다.".into(),
            Some(serde_json::to_value(&old)?),
        ));
    }
    let mut rec = old.clone();
    let mut changed = apply_fields(&mut rec, map, false)?;
    if changed.is_empty() {
        return Ok(old);
    }
    if changed.contains(&"parent_id") {
        check_parent(conn, &rec).await?;
    }
    if auto && actor == "user" {
        for field in LOCKABLE_FIELDS {
            if changed.contains(&field) && !rec.locked_fields.iter().any(|l| l == field) {
                rec.locked_fields.push(field.to_string());
            }
        }
    }
    // The journal day follows the start time unless the caller set it or the fold owns it.
    if changed.contains(&"start_at")
        && !map.contains_key("local_date")
        && !auto
        && rec.kind != "day"
        && let Some(ms) = rec.start_at.as_deref().and_then(parse_ts)
    {
        rec.local_date = Some(cfg.local_date(ms));
    }
    if changed.contains(&"props") || changed.contains(&"parent_id") {
        clean_page_code(&mut rec, Some(&old))?;
    }
    // A new title: the item's own links to itself ([[old title#heading]] in a table of contents)
    // follow in this same revision, as those of other items do in theirs (see follow_rename).
    if changed.contains(&"title")
        && nfc_string(old.title.trim()) != nfc_string(rec.title.trim())
        && let Some(body) = retarget_own_links(conn, &rec, &old.title).await?
    {
        rec.body_md = body;
        if !changed.contains(&"body_md") {
            changed.push("body_md");
        }
    }
    rec.updated_at = next_stamp(Some(&old.updated_at));
    let at = rec.updated_at.clone();
    stamp_work_state(&mut rec, old.work_state.as_deref(), &at);
    write_rev(conn, &old, actor, &rec.updated_at).await?;
    update_item(conn, &mut rec, changed.contains(&"tags")).await?;
    if changed.contains(&"body_md") {
        sync_mentions(conn, &rec).await?;
    }
    if changed.contains(&"title") && nfc_string(old.title.trim()) != nfc_string(rec.title.trim()) {
        follow_rename(conn, &rec, &old.title, actor).await?;
    }
    // Document numbers follow the tree: a moved document continues its new parent, and
    // everything below a document continues that document.
    let tag_changed = crate::codes::tag_of(old.props.get()) != crate::codes::tag_of(rec.props.get());
    if rec.kind == "page"
        && (changed.contains(&"parent_id")
            || tag_changed
            || crate::codes::code_of(old.props.get()) != crate::codes::code_of(rec.props.get()))
    {
        if changed.contains(&"parent_id") || tag_changed {
            match rec.parent_id.clone() {
                Some(parent) => crate::codes::recode_below(conn, &parent).await?,
                // Moved to the top: it keeps its number as its own prefix.
                None => {}
            }
        }
        crate::codes::recode_below(conn, &rec.id).await?;
        rec = load_by_id(conn, id).await?.ok_or(ApiError::NotFound)?;
    }
    // Unlocking hands a field back to the fold: apply the fold's current value right away
    // instead of leaving the owner's old value until the session's next event.
    let unlocked = old.locked_fields.iter().any(|f| !rec.locked_fields.contains(f));
    if auto
        && unlocked
        && let Some((session_id, _)) = rec.source_ref.as_deref().and_then(|r| r.rsplit_once('#'))
    {
        let session_id = session_id.to_string();
        crate::ingest::refold_session(conn, cfg, &session_id).await?;
        rec = load_by_id(conn, id).await?.ok_or(ApiError::NotFound)?;
    }
    Ok(rec)
}

/// `If-Match` on a session entry whose `updated_at` moved on: true when the PATCH can still
/// be applied safely. That is the case when everything written since the client's copy came
/// from the hook (which bumps `updated_at` for every new fact but never touches a locked
/// field) and the PATCH changes locked fields only. Any edit by the owner in between, or a
/// change to a field the fold may have rewritten, stays a conflict.
async fn only_hook_wrote_since(conn: &mut SqliteConnection, old: &ItemRec, map: &Map<String, Value>, expected: &str) -> ApiResult<bool> {
    let Some(expected) = normalize_ts(expected) else {
        return Ok(false);
    };
    let mut probe = old.clone();
    let Ok(changed) = apply_fields(&mut probe, map, false) else {
        // Let the normal path report the validation error.
        return Ok(true);
    };
    // The board's fields are never written by the fold either.
    let fold_never_writes = |f: &str| matches!(f, "work_state" | "sort_key") || old.locked_fields.iter().any(|l| l == f);
    if !changed.iter().all(|f| fold_never_writes(f)) {
        return Ok(false);
    }
    let owner_edit: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM item_rev WHERE item_pk = ?1 AND actor <> 'hook' AND rev_at > ?2 LIMIT 1")
            .bind(old.pk)
            .bind(expected)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(owner_edit.is_none())
}

// ---------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct ListParams {
    kind: Option<String>,
    project: Option<String>,
    tag: Option<String>,
    parent_id: Option<String>,
    status: Option<String>,
    work_state: Option<String>,
    title: Option<String>,
    include_deleted: Option<String>,
    /// The item's number (`props.code`), e.g. `CC-12` or a document number.
    code: Option<String>,
    lite: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

pub(crate) fn parse_limit(raw: Option<&str>, default: i64, max: i64) -> ApiResult<i64> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(s) => s
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0)
            .map(|n| n.min(max))
            .ok_or_else(|| ApiError::bad_request("limit/offset 은 0 이상의 정수여야 합니다.")),
    }
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Default and maximum page size of `GET /items`. A `lite` list is what trees and pickers
/// load in one go, so it defaults to the maximum instead of silently cutting a tree off.
const LIST_DEFAULT_LIMIT: i64 = 500;
const LIST_MAX_LIMIT: i64 = 5000;

/// `GET /api/v1/items`
pub async fn list_items(State(state): State<AppState>, Query(p): Query<ListParams>) -> ApiResult<Response> {
    let lite = matches!(nonempty(&p.lite), Some("true" | "1"));
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(if lite {
        concat!("SELECT ", item_cols_lite!(), " FROM item i WHERE 1 = 1")
    } else {
        concat!("SELECT ", item_cols!(), " FROM item i WHERE 1 = 1")
    });
    if !matches!(nonempty(&p.include_deleted), Some("true" | "1")) {
        qb.push(" AND i.deleted_at IS NULL");
    }
    if let Some(kind) = nonempty(&p.kind) {
        if Kind::parse(kind).is_none() {
            return Err(ApiError::bad_request(format!("kind: 알 수 없는 값입니다: {kind}")));
        }
        qb.push(" AND i.kind = ").push_bind(kind.to_string());
    }
    if let Some(project) = nonempty(&p.project) {
        qb.push(" AND i.project = ").push_bind(nfc_string(project));
    }
    if let Some(status) = nonempty(&p.status) {
        qb.push(" AND i.status = ").push_bind(status.to_string());
    }
    match nonempty(&p.work_state) {
        None => {}
        Some("any") => {
            qb.push(" AND i.work_state IS NOT NULL");
        }
        Some("none") => {
            qb.push(" AND i.work_state IS NULL");
        }
        Some(state) if WORK_STATES.contains(&state) => {
            qb.push(" AND i.work_state = ").push_bind(state.to_string());
        }
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "work_state: planning, todo, doing, ops, done, cancelled, any, none 중 하나여야 합니다: {other}"
            )));
        }
    }
    if let Some(code) = nonempty(&p.code) {
        qb.push(" AND json_extract(i.props, '$.code') = ").push_bind(nfc_string(code));
    }
    if let Some(title) = nonempty(&p.title) {
        // Exact match (titles are stored trimmed and NFC-normalised): `[[Title]]` lookups.
        qb.push(" AND i.title = ").push_bind(nfc_string(title));
    }
    match nonempty(&p.parent_id) {
        Some("root") => {
            qb.push(" AND i.parent_id IS NULL");
        }
        Some(parent) => {
            qb.push(" AND i.parent_id = ").push_bind(parent.to_string());
        }
        None => {}
    }
    if let Some(tag) = nonempty(&p.tag) {
        qb.push(" AND EXISTS (SELECT 1 FROM item_tag xt JOIN tag x ON x.id = xt.tag_id WHERE xt.item_pk = i.pk AND x.name = ")
            .push_bind(nfc_string(tag.trim_start_matches('#')))
            .push(")");
    }
    let default_limit = if lite { LIST_MAX_LIMIT } else { LIST_DEFAULT_LIMIT };
    qb.push(" ORDER BY i.sort_key IS NULL, i.sort_key, i.created_at, i.pk LIMIT ")
        .push_bind(parse_limit(p.limit.as_deref(), default_limit, LIST_MAX_LIMIT)?)
        .push(" OFFSET ")
        .push_bind(parse_limit(p.offset.as_deref(), 0, i64::MAX)?);
    let items: Vec<ItemRec> = qb.build_query_as().fetch_all(&state.db.r).await?;
    if lite {
        // Trees and pickers only need titles: leave out the two large fields.
        let lite: Vec<ItemLite<'_>> = items.iter().map(ItemRec::lite).collect();
        return Ok(json_response(StatusCode::OK, &json!({"items": lite})));
    }
    Ok(json_response(StatusCode::OK, &json!({"items": items})))
}

/// `POST /api/v1/items`
pub async fn create_item(State(state): State<AppState>, ApiJson(map): ApiJson<Map<String, Value>>) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let rec = create_item_tx(&mut tx, &state.cfg, &map).await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::CREATED, &rec))
}

pub async fn links_of(conn: &mut SqliteConnection, id: &str) -> Result<(Vec<Link>, Vec<Link>), sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT src, dst, rel FROM link WHERE src = ?1 UNION ALL SELECT src, dst, rel FROM link WHERE dst = ?1 AND src <> ?1",
    )
    .bind(id)
    .fetch_all(conn)
    .await?;
    let mut out = Vec::new();
    let mut inn = Vec::new();
    for (src, dst, rel) in rows {
        let Some(rel) = Rel::parse(&rel) else {
            continue;
        };
        if src == id {
            out.push(Link { src, dst, rel })
        } else {
            inn.push(Link { src, dst, rel })
        }
    }
    Ok((out, inn))
}

/// `GET /api/v1/items/{id}`
pub async fn get_item(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = state.db.r.acquire().await?;
    let item = load_by_id(&mut conn, &id).await?.ok_or(ApiError::NotFound)?;
    let (links_out, links_in) = links_of(&mut conn, &id).await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({"item": item, "links_out": links_out, "links_in": links_in}),
    ))
}

fn if_match(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(axum::http::header::IF_MATCH)?.to_str().ok()?.trim();
    let v = v.strip_prefix("W/").unwrap_or(v).trim_matches('"');
    (!v.is_empty() && v != "*").then(|| v.to_string())
}

/// `PATCH /api/v1/items/{id}`
pub async fn patch_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    ApiJson(map): ApiJson<Map<String, Value>>,
) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let rec = patch_item_tx(&mut tx, &state.cfg, &id, &map, if_match(&headers).as_deref(), "user").await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}

/// `DELETE /api/v1/items/{id}`: soft delete. Descendants (`parent_id` tree) go to the
/// trash with the same `deleted_at`, so restoring the item brings them back together.
pub async fn delete_item(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let rec = load_by_id(&mut tx, &id).await?.ok_or(ApiError::NotFound)?;
    if rec.deleted_at.is_none() {
        // Restore brings back the descendants that carry the same `deleted_at`, so the stamp
        // of this deletion must differ from that of a descendant deleted on its own just
        // before (possibly within the same millisecond).
        let earlier: Option<String> = sqlx::query_scalar(
            "WITH RECURSIVE sub (id) AS (SELECT ?1 UNION SELECT c.id FROM item c JOIN sub ON c.parent_id = sub.id) \
             SELECT MAX(deleted_at) FROM item WHERE id IN (SELECT id FROM sub)",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        let newest = earlier.as_deref().max(Some(rec.updated_at.as_str()));
        let stamp = next_stamp(newest);
        sqlx::query(
            "WITH RECURSIVE sub (id) AS (SELECT ?1 UNION SELECT c.id FROM item c JOIN sub ON c.parent_id = sub.id WHERE c.deleted_at IS NULL) \
             UPDATE item SET deleted_at = ?2, updated_at = ?2 WHERE id IN (SELECT id FROM sub) AND deleted_at IS NULL",
        )
        .bind(&id)
        .bind(&stamp)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /api/v1/items/{id}/restore`
pub async fn restore_item(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let rec = load_by_id(&mut tx, &id).await?.ok_or(ApiError::NotFound)?;
    if let Some(stamp) = &rec.deleted_at {
        let now = next_stamp(Some(&rec.updated_at));
        // A parent that is still in the trash (or gone) cannot hold a live child: the
        // restored item moves to the top level instead of pointing at a deleted item.
        if let Some(parent) = &rec.parent_id {
            let parent_alive: Option<i64> = sqlx::query_scalar("SELECT 1 FROM item WHERE id = ?1 AND deleted_at IS NULL")
                .bind(parent)
                .fetch_optional(&mut *tx)
                .await?;
            if parent_alive.is_none() {
                sqlx::query("UPDATE item SET parent_id = NULL WHERE id = ?1")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query(
            "WITH RECURSIVE sub (id) AS (SELECT ?1 UNION SELECT c.id FROM item c JOIN sub ON c.parent_id = sub.id WHERE c.deleted_at = ?2) \
             UPDATE item SET deleted_at = NULL, updated_at = ?3 WHERE id IN (SELECT id FROM sub) AND deleted_at = ?2",
        )
        .bind(&id)
        .bind(stamp)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|e| match ApiError::from(e) {
            ApiError::Conflict(_, _) => ApiError::Conflict("같은 날짜의 메모가 이미 있어 복원할 수 없습니다.".into(), None),
            other => other,
        })?;
    }
    let rec = load_by_id(&mut tx, &id).await?.ok_or(ApiError::NotFound)?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}

#[derive(Serialize)]
struct RevOut {
    id: i64,
    rev_at: String,
    actor: String,
    snapshot: Box<RawValue>,
}

/// `GET /api/v1/items/{id}/revisions` (newest first, at most 200)
pub async fn list_revisions(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = state.db.r.acquire().await?;
    let pk: i64 = sqlx::query_scalar("SELECT pk FROM item WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(ApiError::NotFound)?;
    let rows: Vec<(i64, String, String, String)> =
        sqlx::query_as("SELECT id, rev_at, actor, snapshot FROM item_rev WHERE item_pk = ?1 ORDER BY id DESC LIMIT 200")
            .bind(pk)
            .fetch_all(&mut *conn)
            .await?;
    let revisions: Vec<RevOut> = rows
        .into_iter()
        .filter_map(|(id, rev_at, actor, snapshot)| {
            RawValue::from_string(snapshot).ok().map(|snapshot| RevOut {
                id,
                rev_at,
                actor,
                snapshot,
            })
        })
        .collect();
    Ok(json_response(StatusCode::OK, &json!({"revisions": revisions})))
}

/// `POST /api/v1/items/{id}/revisions/{rev_id}/restore`: bring the editable fields back to
/// a snapshot. This is itself an edit: the current state is saved as a new revision.
pub async fn restore_revision(State(state): State<AppState>, Path((id, rev_id)): Path<(String, String)>) -> ApiResult<Response> {
    let rev_id: i64 = rev_id.parse().map_err(|_| ApiError::NotFound)?;
    let mut tx = state.db.begin().await?;
    let snapshot: String = sqlx::query_scalar(
        "SELECT r.snapshot FROM item_rev r JOIN item i ON i.pk = r.item_pk WHERE i.id = ?1 AND r.id = ?2 AND i.deleted_at IS NULL",
    )
    .bind(&id)
    .bind(rev_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let snap: Map<String, Value> = serde_json::from_str(&snapshot)?;
    let mut patch = Map::new();
    for key in [
        "title",
        "body_md",
        "parent_id",
        "start_at",
        "end_at",
        "all_day",
        "local_date",
        "status",
        "work_state",
        "progress",
        "project",
        "tags",
        "props",
        "sort_key",
    ] {
        if let Some(v) = snap.get(key) {
            patch.insert(key.to_string(), v.clone());
        }
    }
    // The old parent may be gone by now; keep the current parent in that case.
    if let Some(parent) = patch.get("parent_id").and_then(Value::as_str) {
        let alive: Option<i64> = sqlx::query_scalar("SELECT 1 FROM item WHERE id = ?1 AND deleted_at IS NULL")
            .bind(parent)
            .fetch_optional(&mut *tx)
            .await?;
        if alive.is_none() {
            patch.remove("parent_id");
        }
    }
    let rec = patch_item_tx(&mut tx, &state.cfg, &id, &patch, None, "user").await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}

/// `POST /api/v1/items/{id}/merge-pending`
pub async fn merge_pending(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let old = load_by_id(&mut tx, &id)
        .await?
        .filter(|r| r.deleted_at.is_none())
        .ok_or(ApiError::NotFound)?;
    let Some(pending) = old.pending_md.clone() else {
        return Ok(json_response(StatusCode::OK, &old));
    };
    let mut rec = old.clone();
    let body = rec.body_md.trim_end();
    rec.body_md = if body.is_empty() {
        pending
    } else {
        format!("{body}\n\n---\n\n{pending}")
    };
    rec.pending_md = None;
    rec.updated_at = next_stamp(Some(&old.updated_at));
    write_rev(&mut tx, &old, "user", &rec.updated_at).await?;
    update_item(&mut tx, &mut rec, false).await?;
    sync_mentions(&mut tx, &rec).await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_links_follow_a_new_title() {
        let body = "앞 [[설계 메모]] 과 [[ 설계 메모 |메모]] 그리고 [[설계 메모#로그인 처리]], [[설계 메모 2]]\n`[[설계 메모]]` 는 코드\n```\n[[설계 메모]]\n```\n끝 [[설계 메모]]";
        let want = "앞 [[설계안]] 과 [[설계안|메모]] 그리고 [[설계안#로그인 처리]], [[설계 메모 2]]\n`[[설계 메모]]` 는 코드\n```\n[[설계 메모]]\n```\n끝 [[설계안]]";
        let none = HashSet::new();
        assert_eq!(retarget_wiki_links(body, "설계 메모", "설계안", &none).as_deref(), Some(want));
        assert_eq!(
            retarget_wiki_links("[[다른 문서]] 와 [[ 닫히지 않음", "설계 메모", "설계안", &none),
            None
        );
        assert_eq!(retarget_wiki_links("[[A#B]]", "A#B", "C", &none).as_deref(), Some("[[C]]"));
        // A link that leads to another item stays, though it begins with the old title.
        let elsewhere = HashSet::from(["회의 #2".to_string()]);
        assert_eq!(
            retarget_wiki_links("[[회의]] [[회의 #2]] [[회의#안건]]", "회의", "정기 회의", &elsewhere).as_deref(),
            Some("[[정기 회의]] [[회의 #2]] [[정기 회의#안건]]")
        );
        // A title that holds a '#' itself, with a heading after it.
        assert_eq!(
            retarget_wiki_links(
                "[[쓰기 #2#머리|표시]] [[쓰기 #20#머리]] [[쓰기#머리]]",
                "쓰기 #2",
                "쓰기 대상",
                &none
            )
            .as_deref(),
            Some("[[쓰기 대상#머리|표시]] [[쓰기 #20#머리]] [[쓰기#머리]]")
        );
    }

    #[test]
    fn wiki_links_are_extracted() {
        let body = "앞 [[설계 메모]] 그리고 [[01JABC|별칭]] 또 [[설계 메모]]\n[[끝나지\n않음]] [[ ]] [[마지막]]";
        assert_eq!(wiki_links(body), vec!["설계 메모", "01JABC", "마지막"]);
        assert!(wiki_links("링크 없음 [단일] ]] [[").is_empty());
    }

    #[test]
    fn tags_are_cleaned() {
        assert_eq!(clean_tags(["  #회의 ", "api", "회의", "", "#"].into_iter()), vec!["api", "회의"]);
    }

    #[test]
    fn apply_fields_validates_and_tracks_changes() {
        let mut rec = ItemRec::blank(Kind::Task);
        let map = json!({"title": " 간트 붙이기 ", "status": "doing", "progress": 40, "tags": ["#ui", "간트"], "start_at": "2026-12-09T09:00:00+09:00", "id": "ignored"});
        let changed = apply_fields(&mut rec, map.as_object().unwrap(), true).unwrap();
        // A task's work_state follows its status.
        assert_eq!(changed, vec!["title", "start_at", "status", "work_state", "progress", "tags"]);
        assert_eq!(rec.work_state.as_deref(), Some("doing"));
        assert_eq!(rec.title, "간트 붙이기");
        assert_eq!(rec.start_at.as_deref(), Some("2026-12-09T00:00:00.000Z"));
        assert_eq!(rec.tags, vec!["ui", "간트"]);

        // Same values again: nothing changed.
        let again = apply_fields(&mut rec, map.as_object().unwrap(), false).unwrap();
        assert!(again.is_empty());

        for bad in [
            json!({"status": "live"}),
            json!({"progress": 101}),
            json!({"start_at": "어제"}),
            json!({"end_at": "2026-12-08T00:00:00Z"}),
            json!({"tags": "문자열"}),
            json!({"local_date": "2026-13-40"}),
            json!({"kind": "page"}),
            json!({"locked_fields": ["facts"]}),
            json!({"title": 3}),
            json!({"work_state": "final"}),
            json!({"work_state": 1}),
            json!({"work_state": "done", "status": "todo"}),
            json!({"work_state": "done", "status": null}),
        ] {
            let mut copy = rec.clone();
            assert!(
                matches!(
                    apply_fields(&mut copy, bad.as_object().unwrap(), false),
                    Err(ApiError::Validation(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn work_state_is_the_status_of_a_task_and_free_for_other_kinds() {
        let apply = |rec: &mut ItemRec, v: Value| apply_fields(rec, v.as_object().unwrap(), false).unwrap();
        let mut task = ItemRec::blank(Kind::Task);
        assert_eq!(apply(&mut task, json!({"work_state": "done"})), vec!["status", "work_state"]);
        assert_eq!((task.status.as_deref(), task.work_state.as_deref()), (Some("done"), Some("done")));
        assert_eq!(apply(&mut task, json!({"status": "todo"})), vec!["status", "work_state"]);
        assert_eq!((task.status.as_deref(), task.work_state.as_deref()), (Some("todo"), Some("todo")));
        // Both, in agreement.
        assert_eq!(
            apply(&mut task, json!({"status": "cancelled", "work_state": "cancelled"})),
            vec!["status", "work_state"]
        );
        assert!(apply(&mut task, json!({"status": "cancelled", "work_state": "cancelled"})).is_empty());

        // An entry's status keeps meaning live/final/trivial.
        let mut entry = ItemRec::blank(Kind::Entry);
        entry.status = Some("final".into());
        assert_eq!(apply(&mut entry, json!({"work_state": "doing"})), vec!["work_state"]);
        assert_eq!(
            (entry.status.as_deref(), entry.work_state.as_deref()),
            (Some("final"), Some("doing"))
        );
        assert_eq!(apply(&mut entry, json!({"status": "trivial"})), vec!["status"]);
        assert_eq!(entry.work_state.as_deref(), Some("doing"));
        assert_eq!(apply(&mut entry, json!({"work_state": null})), vec!["work_state"]);
        assert_eq!(entry.work_state, None);

        let mut stamped = ItemRec::blank(Kind::Page);
        stamped.work_state = Some("todo".into());
        stamp_work_state(&mut stamped, None, "2026-12-01T00:00:00.000Z");
        assert_eq!(stamped.work_state_at.as_deref(), Some("2026-12-01T00:00:00.000Z"));
        // Unchanged state: the stamp stays.
        stamp_work_state(&mut stamped, Some("todo"), "2026-12-02T00:00:00.000Z");
        assert_eq!(stamped.work_state_at.as_deref(), Some("2026-12-01T00:00:00.000Z"));
        stamped.work_state = None;
        stamp_work_state(&mut stamped, Some("todo"), "2026-12-03T00:00:00.000Z");
        assert_eq!(stamped.work_state_at, None);
    }

    #[test]
    fn next_stamp_is_strictly_increasing() {
        let far = "2999-01-01T00:00:00.000Z";
        assert_eq!(next_stamp(Some(far)), "2999-01-01T00:00:00.001Z");
        assert!(next_stamp(Some("2000-01-01T00:00:00.000Z")).as_str() > "2026");
    }

    #[test]
    fn a_new_document_starts_on_the_local_day() {
        let cfg = Config::default(); // Asia/Seoul, journal day turns at 04:00
        let at = |s: &str| parse_ts(s).unwrap();
        // 01:30 in Seoul on the 18th is still the 17th in UTC (and in the journal).
        let mut rec = ItemRec::blank(Kind::Page);
        default_page_start(&mut rec, &cfg, at("2026-12-17T16:30:00Z"));
        assert_eq!(rec.start_at.as_deref(), Some("2026-12-17T15:00:00.000Z"));
        assert!(rec.all_day);
        assert_eq!(rec.end_at, None);
        assert_eq!(rec.local_date.as_deref(), Some("2026-12-18"));
        // 23:59 in Seoul: the same day, not the next UTC one.
        let mut rec = ItemRec::blank(Kind::Page);
        default_page_start(&mut rec, &cfg, at("2026-12-17T14:59:00Z"));
        assert_eq!(rec.start_at.as_deref(), Some("2026-12-16T15:00:00.000Z"));
        assert_eq!(rec.local_date.as_deref(), Some("2026-12-17"));
        // An end the caller gave before that day: no start that would come after it.
        let mut rec = ItemRec::blank(Kind::Page);
        rec.end_at = Some("2026-12-01T14:59:00.000Z".into());
        default_page_start(&mut rec, &cfg, at("2026-12-17T16:30:00Z"));
        assert_eq!(rec.start_at, None);
        assert!(!rec.all_day);
    }
}
