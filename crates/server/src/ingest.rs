//! Ingest of Claude Code session events and the re-fold into journal entries.
//!
//! Events are stored idempotently (`INSERT OR IGNORE` on the client's event id), then ALL
//! events of the session are folded again and the entries are upserted on
//! `(source = 'claude_code', source_ref = '<session_id>#<local_date>')`. Fields the owner
//! edited (`locked_fields`) are never overwritten.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::items::{self, ItemRec};
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::value::RawValue;
use sqlx::SqliteConnection;
use workspace_core::time::{fmt_ts, normalize_ts, now_ms, parse_ts};
use workspace_core::{FoldedEntry, IngestRequest, IngestResponse, Kind, SessionEvent, fold_session, redact_value};

const SOURCE: &str = "claude_code";
/// The hook writes at most one revision per item in this window (its content can always be
/// re-derived from the stored events; revisions exist to protect what a person wrote).
const HOOK_REV_COALESCE_MS: i64 = 30 * 60 * 1000;
const MAX_EVENTS_PER_BATCH: usize = 5000;

/// `POST /api/v1/ingest/claude-code/sessions/{session_id}/events`
pub async fn ingest(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    ApiJson(req): ApiJson<IngestRequest>,
) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let resp = ingest_tx(&mut tx, &state.cfg, &session_id, req).await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &resp))
}

/// A session id the event store and the entry keys (`<session_id>#<date>`) can hold.
pub fn valid_session_id(session_id: &str) -> ApiResult<&str> {
    let session_id = session_id.trim();
    if session_id.is_empty() || session_id.len() > 200 || session_id.contains('#') || session_id.chars().any(char::is_control) {
        return Err(ApiError::validation("session_id 가 올바르지 않습니다."));
    }
    Ok(session_id)
}

/// Store a batch and re-fold the session.
pub async fn ingest_tx(conn: &mut SqliteConnection, cfg: &Config, session_id: &str, req: IngestRequest) -> ApiResult<IngestResponse> {
    let session_id = valid_session_id(session_id)?;
    if req.events.len() > MAX_EVENTS_PER_BATCH {
        return Err(ApiError::validation("한 번에 보낼 수 있는 이벤트는 5000개까지입니다."));
    }
    let (accepted, duplicates) = store_events(conn, session_id, req.events).await?;
    let entry_ids = if accepted > 0 {
        refold_session(conn, cfg, session_id).await?
    } else {
        session_entry_ids(conn, session_id).await?
    };
    Ok(IngestResponse {
        accepted,
        duplicates,
        entry_ids,
    })
}

/// Store events idempotently (`INSERT OR IGNORE` on the event id) without folding.
/// Returns how many were new and how many were already stored.
pub async fn store_events(conn: &mut SqliteConnection, session_id: &str, events: Vec<SessionEvent>) -> ApiResult<(u32, u32)> {
    let received = fmt_ts(now_ms());
    let mut accepted = 0u32;
    let mut duplicates = 0u32;
    for mut ev in events {
        // An event without an id cannot be de-duplicated; an event without a kind means nothing.
        if ev.id.trim().is_empty() || ev.id.len() > 100 || ev.kind.trim().is_empty() || ev.kind.len() > 60 {
            continue;
        }
        // Server-side second pass of redaction (the client already redacted once).
        redact_value(&mut ev.payload);
        let ts = normalize_ts(&ev.ts).unwrap_or_else(|| received.clone());
        let payload = if ev.payload.is_null() {
            "{}".to_string()
        } else {
            ev.payload.to_string()
        };
        let res = sqlx::query(
            "INSERT OR IGNORE INTO session_event (id, session_id, ts, kind, payload, received_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(ev.id.trim())
        .bind(session_id)
        .bind(ts)
        .bind(ev.kind.trim())
        .bind(payload)
        .bind(&received)
        .execute(&mut *conn)
        .await?;
        if res.rows_affected() > 0 {
            accepted += 1;
        } else {
            duplicates += 1;
        }
    }
    Ok((accepted, duplicates))
}

/// Store an event, replacing a stored one with the same id (for the few events that stand
/// for the current state of something, such as the session's title).
pub async fn put_event(conn: &mut SqliteConnection, session_id: &str, mut ev: SessionEvent) -> ApiResult<()> {
    redact_value(&mut ev.payload);
    let received = fmt_ts(now_ms());
    let ts = normalize_ts(&ev.ts).unwrap_or_else(|| received.clone());
    sqlx::query(
        "INSERT INTO session_event (id, session_id, ts, kind, payload, received_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (id) DO UPDATE SET ts = excluded.ts, kind = excluded.kind, payload = excluded.payload, received_at = excluded.received_at \
         WHERE session_event.session_id = excluded.session_id",
    )
    .bind(ev.id.trim())
    .bind(session_id)
    .bind(ts)
    .bind(ev.kind.trim())
    .bind(ev.payload.to_string())
    .bind(&received)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn session_entry_ids(conn: &mut SqliteConnection, session_id: &str) -> Result<Vec<String>, sqlx::Error> {
    // source_ref is '<session_id>#<date>'; '$' is the character right after '#'.
    sqlx::query_scalar(
        "SELECT id FROM item WHERE source = 'claude_code' AND source_ref >= ?1 AND source_ref < ?2 AND deleted_at IS NULL ORDER BY source_ref",
    )
    .bind(format!("{session_id}#"))
    .bind(format!("{session_id}$"))
    .fetch_all(conn)
    .await
}

fn facts_raw(entry: &FoldedEntry) -> Option<Box<RawValue>> {
    serde_json::to_string(&entry.facts).ok().and_then(|s| RawValue::from_string(s).ok())
}

fn same_raw(a: &Option<Box<RawValue>>, b: &Option<Box<RawValue>>) -> bool {
    a.as_ref().map(|r| r.get()) == b.as_ref().map(|r| r.get())
}

/// Fold all stored events of a session and upsert its entries. Returns the entry ids in
/// date order.
pub async fn refold_session(conn: &mut SqliteConnection, cfg: &Config, session_id: &str) -> ApiResult<Vec<String>> {
    let ids = refold_session_entries(conn, cfg, session_id).await?;
    // Every entry of the session shows the session's number (CC-<n>).
    crate::codes::stamp_session(conn, session_id).await?;
    Ok(ids)
}

async fn refold_session_entries(conn: &mut SqliteConnection, cfg: &Config, session_id: &str) -> ApiResult<Vec<String>> {
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT id, ts, kind, payload FROM session_event WHERE session_id = ?1 ORDER BY ts, id")
            .bind(session_id)
            .fetch_all(&mut *conn)
            .await?;
    let events: Vec<SessionEvent> = rows
        .into_iter()
        .map(|(id, ts, kind, payload)| SessionEvent {
            id,
            ts,
            kind,
            payload: serde_json::from_str(&payload).unwrap_or_default(),
        })
        .collect();
    if events.is_empty() {
        // Nothing to fold from (the events were removed, or never stored): leave whatever
        // entries exist alone instead of treating all of them as stale.
        return Ok(session_entry_ids(conn, session_id).await?);
    }
    // A project the owner renamed or merged into another (`project_alias`): sessions that
    // report the old name are folded under the new one.
    let aliases: Vec<(String, String)> = sqlx::query_as("SELECT old_name, new_name FROM project_alias")
        .fetch_all(&mut *conn)
        .await?;
    let alias = |name: &str| aliases.iter().find(|(old, _)| old == name).map(|(_, new)| new.clone());
    let mut events = events;
    if !aliases.is_empty() {
        for ev in events.iter_mut().filter(|e| e.kind == workspace_core::event_kind::SESSION_START) {
            if let Some(new) = ev.payload.get("project").and_then(|p| p.as_str()).and_then(alias) {
                ev.payload["project"] = serde_json::Value::String(new);
            }
        }
    }
    let mut folded = fold_session(session_id, &events, &cfg.fold_config());
    for entry in &mut folded {
        // The project came from the repository name (no `project` in the start event).
        if let Some(new) = entry.project.as_deref().and_then(alias) {
            entry.facts.project = Some(new.clone());
            entry.project = Some(new);
        }
    }

    let mut ids: Vec<String> = Vec::with_capacity(folded.len());
    // Entries the owner moved to the trash keep receiving facts, but are not reported back.
    let mut live_ids: Vec<String> = Vec::with_capacity(folded.len());
    for entry in &folded {
        let (id, live) = match items::load_by_source_ref(conn, SOURCE, &entry.source_ref).await? {
            None => (insert_entry(conn, entry).await?, true),
            Some(old) => {
                let live = old.deleted_at.is_none();
                (update_entry(conn, old, entry).await?, live)
            }
        };
        if live {
            live_ids.push(id.clone());
        }
        ids.push(id);
    }
    // A session that spans several journal days: later entry continues the earlier one.
    for pair in ids.windows(2) {
        sqlx::query("INSERT OR IGNORE INTO link (src, dst, rel) VALUES (?1, ?2, 'continues')")
            .bind(&pair[1])
            .bind(&pair[0])
            .execute(&mut *conn)
            .await?;
    }
    // Entries the fold no longer produces (for example after the time zone setting changed)
    // go to the trash unless the owner edited them.
    let stale: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, locked_fields FROM item WHERE source = 'claude_code' AND source_ref >= ?1 AND source_ref < ?2 AND deleted_at IS NULL",
    )
    .bind(format!("{session_id}#"))
    .bind(format!("{session_id}$"))
    .fetch_all(&mut *conn)
    .await?;
    for (id, locked) in stale {
        if !ids.contains(&id) && locked == "[]" {
            let now = fmt_ts(now_ms());
            sqlx::query("UPDATE item SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2")
                .bind(now)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(live_ids)
}

async fn insert_entry(conn: &mut SqliteConnection, entry: &FoldedEntry) -> ApiResult<String> {
    let mut rec = ItemRec::blank(Kind::Entry);
    rec.title = entry.title.clone();
    rec.body_md = entry.body_md.clone();
    rec.rendered_md = Some(entry.body_md.clone());
    rec.start_at = Some(entry.start_at.clone());
    rec.end_at = Some(entry.end_at.clone());
    rec.local_date = Some(entry.local_date.clone());
    rec.status = Some(entry.status.clone());
    rec.project = entry.project.clone();
    rec.tags = items::clean_tags(entry.tags.iter().map(String::as_str));
    rec.rendered_tags = rec.tags.clone();
    rec.facts = facts_raw(entry);
    rec.source = SOURCE.to_string();
    rec.source_ref = Some(entry.source_ref.clone());
    let now = fmt_ts(now_ms());
    rec.created_at = now.clone();
    rec.updated_at = now;
    items::insert_item(conn, &mut rec).await?;
    Ok(rec.id)
}

async fn update_entry(conn: &mut SqliteConnection, old: ItemRec, entry: &FoldedEntry) -> ApiResult<String> {
    let locked = |field: &str| old.locked_fields.iter().any(|l| l == field);
    let mut rec = old.clone();

    if !locked("title") {
        rec.title = entry.title.clone();
    }
    if locked("body_md") {
        // Keep what the owner wrote; park a changed rendering for them to merge.
        if old.rendered_md.as_deref() != Some(entry.body_md.as_str()) {
            rec.pending_md = Some(entry.body_md.clone()).filter(|b| !b.is_empty());
        }
    } else {
        rec.body_md = entry.body_md.clone();
        // The body is the fold's again, so nothing is waiting to be merged into it.
        rec.pending_md = None;
    }
    rec.rendered_md = Some(entry.body_md.clone());
    if !locked("start_at") {
        rec.start_at = Some(entry.start_at.clone());
    }
    if !locked("end_at") {
        rec.end_at = Some(entry.end_at.clone());
    }
    if !locked("project") {
        rec.project = entry.project.clone();
    }
    if !locked("tags") {
        // The fold only ever adds tags, and adds each one once: a tag it already put on the
        // entry (`rendered_tags`) and the owner has since renamed, merged or removed is not
        // added again. Tags put on the entry by other means stay.
        let from_fold = items::clean_tags(entry.tags.iter().map(String::as_str));
        let fresh = from_fold.iter().filter(|t| !old.rendered_tags.contains(t));
        rec.tags = items::clean_tags(old.tags.iter().chain(fresh).map(String::as_str));
        rec.rendered_tags = items::clean_tags(old.rendered_tags.iter().chain(from_fold.iter()).map(String::as_str));
    }
    // The journal day and the status belong to the owner once they changed them.
    if !locked("local_date") {
        rec.local_date = Some(entry.local_date.clone());
    }
    if !locked("status") {
        rec.status = Some(entry.status.clone());
    }
    rec.facts = facts_raw(entry);

    let tags_changed = rec.tags != old.tags;
    let narrative_changed = rec.title != old.title || rec.body_md != old.body_md;
    let changed = narrative_changed
        || tags_changed
        || rec.rendered_tags != old.rendered_tags
        || rec.pending_md != old.pending_md
        || rec.rendered_md != old.rendered_md
        || rec.start_at != old.start_at
        || rec.end_at != old.end_at
        || rec.project != old.project
        || rec.local_date != old.local_date
        || rec.status != old.status
        || !same_raw(&rec.facts, &old.facts);
    if !changed {
        return Ok(old.id);
    }
    rec.updated_at = items::next_stamp(Some(&old.updated_at));
    if narrative_changed {
        let last_hook_rev: Option<String> =
            sqlx::query_scalar("SELECT rev_at FROM item_rev WHERE item_pk = ?1 AND actor = 'hook' ORDER BY id DESC LIMIT 1")
                .bind(old.pk)
                .fetch_optional(&mut *conn)
                .await?;
        let recent = last_hook_rev
            .as_deref()
            .and_then(parse_ts)
            .map(|t| now_ms() - t < HOOK_REV_COALESCE_MS)
            .unwrap_or(false);
        if !recent {
            items::write_rev(conn, &old, "hook", &rec.updated_at).await?;
        }
    }
    items::update_item(conn, &mut rec, tags_changed).await?;
    Ok(rec.id)
}

/// Re-fold every stored session (used by `kjko-workspace reindex`). Returns the number of sessions.
pub async fn refold_all(conn: &mut SqliteConnection, cfg: &Config) -> ApiResult<usize> {
    let sessions: Vec<String> = sqlx::query_scalar("SELECT DISTINCT session_id FROM session_event ORDER BY session_id")
        .fetch_all(&mut *conn)
        .await?;
    for s in &sessions {
        refold_session(conn, cfg, s).await?;
    }
    Ok(sessions.len())
}
