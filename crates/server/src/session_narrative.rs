//! Attaching a write-up (`narrative` event) to a session that is already stored.
//!
//! Used by `journal_note` over HTTP (`mcp_http.rs`) and by its REST twin
//! `POST /api/v1/ingest/claude-code/sessions/{session_id}/narrative`.
//!
//! When the write-up is stamped decides which journal day it lands on:
//! - a session that is still going (its latest event is less than
//!   [`LIVE_WINDOW_MS`] old and it has not ended) gets it stamped now;
//! - a finished or imported session gets it stamped one millisecond after its latest
//!   event, so it folds into the entry of the day the work happened, not today;
//! - with an explicit `date`, one millisecond after the session's latest event on that
//!   journal day.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::hook_ingest::{REDACTOR, ids};
use crate::ingest;
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqliteConnection;
use workspace_core::time::{fmt_ts, local_date_of, now_ms, parse_date, parse_ts};
use workspace_core::{NarrativePayload, SessionEvent, event_kind, journal_tool};

/// A session whose latest event is younger than this (and which has not ended) is still
/// being worked in.
pub const LIVE_WINDOW_MS: i64 = 30 * 60 * 1000;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Attached {
    pub session_id: String,
    /// `live` (stamped now) or `finished` (stamped inside the session's time).
    pub mode: &'static str,
    pub stamped_at: String,
    /// Journal day the write-up landed on.
    pub local_date: String,
    /// False when exactly this write-up was already attached.
    pub accepted: bool,
    pub entry_ids: Vec<String>,
}

/// Attach `payload` to `session_id`. `Ok(None)` when no event of that session is stored.
pub async fn attach(
    conn: &mut SqliteConnection,
    cfg: &Config,
    session_id: &str,
    payload: &NarrativePayload,
    date: Option<&str>,
) -> ApiResult<Option<Attached>> {
    let session_id = ingest::valid_session_id(session_id)?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT ts, kind FROM session_event WHERE session_id = ?1 AND kind <> 'session_title' ORDER BY ts, id")
            .bind(session_id)
            .fetch_all(&mut *conn)
            .await?;
    let events: Vec<(i64, &str)> = rows
        .iter()
        .filter_map(|(ts, kind)| parse_ts(ts).map(|t| (t, kind.as_str())))
        .collect();
    if events.is_empty() {
        return Ok(None);
    }
    let fold = cfg.fold_config();
    let day_of = |ts: i64| local_date_of(ts, &fold.tz, fold.day_boundary_hour);
    // The end of a session is not work; a write-up goes before it.
    let work = || events.iter().filter(|(_, k)| *k != event_kind::SESSION_END);
    let ended = events
        .iter()
        .rev()
        .find(|(_, k)| *k != event_kind::NARRATIVE)
        .is_some_and(|(_, k)| *k == event_kind::SESSION_END);
    let now = now_ms();

    let (stamp, mode) = match date {
        Some(d) => {
            let d = d.trim();
            if parse_date(d).is_none() {
                return Err(ApiError::validation("date 는 YYYY-MM-DD 형식이어야 합니다."));
            }
            let last = work().filter(|(ts, _)| day_of(*ts) == d).map(|(ts, _)| *ts).max();
            match last {
                Some(ts) => (ts + 1, "finished"),
                None => return Err(ApiError::validation("그 날짜에는 이 세션의 기록이 없습니다.")),
            }
        }
        None => {
            let last = work().map(|(ts, _)| *ts).max().unwrap_or(events[events.len() - 1].0 - 2);
            if !ended && now - last <= LIVE_WINDOW_MS {
                (now.max(last + 1), "live")
            } else {
                (last + 1, "finished")
            }
        }
    };

    let value = serde_json::to_value(payload)?;
    let event = SessionEvent {
        id: ids::narrative(session_id, &value.to_string()),
        ts: fmt_ts(stamp),
        kind: event_kind::NARRATIVE.to_string(),
        payload: value,
    };
    let (accepted, _) = ingest::store_events(conn, session_id, vec![event]).await?;
    let entry_ids = if accepted > 0 {
        ingest::refold_session(conn, cfg, session_id).await?
    } else {
        ingest::session_entry_ids(conn, session_id).await?
    };
    Ok(Some(Attached {
        session_id: session_id.to_string(),
        mode,
        stamped_at: fmt_ts(stamp),
        local_date: day_of(stamp),
        accepted: accepted > 0,
        entry_ids,
    }))
}

/// `POST /api/v1/ingest/claude-code/sessions/{session_id}/narrative`
///
/// Body: the fields of `journal_note` (`summary` required; `done`, `decisions`,
/// `tests_note`, `remaining`, `tags`) and optionally `date`.
pub async fn post_narrative(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let payload = journal_tool::narrative_from_args(&body, &REDACTOR).map_err(ApiError::validation)?;
    let date = body.get("date").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty());
    let mut tx = state.db.begin().await?;
    let attached = attach(&mut tx, &state.cfg, &session_id, &payload, date).await?;
    tx.commit().await?;
    match attached {
        Some(a) => Ok(json_response(StatusCode::OK, &a)),
        None => Err(ApiError::NotFound),
    }
}
