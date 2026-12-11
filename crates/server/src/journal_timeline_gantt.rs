//! The three views over the `item` table: journal, timetable and Gantt.

use crate::error::{ApiError, ApiResult};
use crate::items::{ItemRec, item_cols};
use crate::router::{AppState, json_response};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use workspace_core::text::nfc_string;
use workspace_core::time::{add_days, fmt_ts, parse_date, parse_ts};

// ---------------------------------------------------------------------------------------
// Journal
// ---------------------------------------------------------------------------------------

#[derive(Serialize)]
struct JournalDay {
    date: String,
    day: Option<ItemRec>,
    entries: Vec<ItemRec>,
    prev_date: Option<String>,
    next_date: Option<String>,
}

/// `GET /api/v1/journal/{date}` (`date` may be `today`)
pub async fn journal_day(State(state): State<AppState>, Path(date): Path<String>) -> ApiResult<Response> {
    let date = if date == "today" {
        state.cfg.today()
    } else {
        parse_date(&date)
            .ok_or_else(|| ApiError::bad_request("날짜는 YYYY-MM-DD 형식이어야 합니다."))?
            .to_string()
    };
    let mut conn = state.db.r.acquire().await?;
    let rows: Vec<ItemRec> = sqlx::query_as(concat!(
        "SELECT ",
        item_cols!(),
        " FROM item i WHERE i.kind IN ('entry', 'day') AND i.local_date = ?1 AND i.deleted_at IS NULL \
         AND (i.project IS NULL OR i.project NOT IN (SELECT name FROM project_hidden)) \
         ORDER BY i.start_at IS NULL, i.start_at, i.created_at, i.pk"
    ))
    .bind(&date)
    .fetch_all(&mut *conn)
    .await?;
    let mut day = None;
    let mut entries = Vec::with_capacity(rows.len());
    for rec in rows {
        if rec.kind == "day" {
            day = Some(rec);
        } else {
            entries.push(rec);
        }
    }
    let prev_date: Option<String> =
        sqlx::query_scalar("SELECT MAX(local_date) FROM item WHERE kind = 'entry' AND local_date < ?1 AND deleted_at IS NULL AND (project IS NULL OR project NOT IN (SELECT name FROM project_hidden))")
            .bind(&date)
            .fetch_one(&mut *conn)
            .await?;
    let next_date: Option<String> =
        sqlx::query_scalar("SELECT MIN(local_date) FROM item WHERE kind = 'entry' AND local_date > ?1 AND deleted_at IS NULL AND (project IS NULL OR project NOT IN (SELECT name FROM project_hidden))")
            .bind(&date)
            .fetch_one(&mut *conn)
            .await?;
    Ok(json_response(
        StatusCode::OK,
        &JournalDay {
            date,
            day,
            entries,
            prev_date,
            next_date,
        },
    ))
}

#[derive(Serialize)]
struct RangeDay {
    date: String,
    entry_count: i64,
    active_minutes: i64,
    projects: Vec<String>,
    trivial_count: i64,
}

#[derive(Deserialize)]
pub struct RangeParams {
    from: Option<String>,
    to: Option<String>,
}

/// `GET /api/v1/journal?from=&to=`: one row per day that has entries. Defaults to the last
/// 31 days up to today.
pub async fn journal_range(State(state): State<AppState>, Query(p): Query<RangeParams>) -> ApiResult<Response> {
    let bad = || ApiError::bad_request("from, to 는 YYYY-MM-DD 형식이어야 합니다.");
    let to = match p.to.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => parse_date(s).ok_or_else(bad)?.to_string(),
        None => state.cfg.today(),
    };
    let from = match p.from.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => parse_date(s).ok_or_else(bad)?.to_string(),
        None => add_days(&to, -30).unwrap_or_else(|| to.clone()),
    };
    // A flat index range scan, grouped here: SQLite would otherwise answer a per-day
    // DISTINCT project subquery by walking every entry of the project index.
    let rows: Vec<(String, i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT local_date, active_minutes, status, project FROM item \
         WHERE kind = 'entry' AND local_date >= ?1 AND local_date <= ?2 AND deleted_at IS NULL \
         AND (project IS NULL OR project NOT IN (SELECT name FROM project_hidden)) ORDER BY local_date",
    )
    .bind(&from)
    .bind(&to)
    .fetch_all(&state.db.r)
    .await?;
    let mut days: Vec<RangeDay> = Vec::new();
    for (date, minutes, status, project) in rows {
        if days.last().map(|d| d.date != date).unwrap_or(true) {
            days.push(RangeDay {
                date,
                entry_count: 0,
                active_minutes: 0,
                projects: Vec::new(),
                trivial_count: 0,
            });
        }
        let day = days.last_mut().expect("a day was just pushed");
        day.entry_count += 1;
        day.active_minutes += minutes;
        if status.as_deref() == Some("trivial") {
            day.trivial_count += 1;
        }
        if let Some(p) = project
            && !day.projects.contains(&p)
        {
            day.projects.push(p);
        }
    }
    for day in &mut days {
        day.projects.sort();
    }
    Ok(json_response(StatusCode::OK, &json!({"days": days})))
}

// ---------------------------------------------------------------------------------------
// Timetable
// ---------------------------------------------------------------------------------------

#[derive(Serialize)]
struct TimelineEvent {
    event_id: String,
    item_id: String,
    kind: String,
    title: String,
    start: String,
    end: String,
    actual: bool,
    editable: bool,
    project: Option<String>,
    tags: Vec<String>,
    status: Option<String>,
    work_state: Option<String>,
    parent_id: Option<String>,
}

#[derive(sqlx::FromRow)]
struct TimelineRow {
    id: String,
    kind: String,
    title: String,
    start_at: String,
    end_at: Option<String>,
    project: Option<String>,
    status: Option<String>,
    work_state: Option<String>,
    parent_id: Option<String>,
    spans: Option<String>,
    tags: Option<String>,
}

/// Items start at most this long before the window and still overlap it. Blocks and entries
/// are day-sized, so a generous bound keeps the index range scan short.
const TIMELINE_LOOKBACK_MS: i64 = 31 * 24 * 60 * 60 * 1000;
/// Drawn length of an item that has a start but no end.
const DEFAULT_EVENT_MS: i64 = 15 * 60 * 1000;

/// `GET /api/v1/timeline?from=&to=`
pub async fn timeline(State(state): State<AppState>, Query(p): Query<RangeParams>) -> ApiResult<Response> {
    let bad = || ApiError::bad_request("from, to 는 RFC 3339 시각이어야 합니다.");
    let from_ms = p.from.as_deref().and_then(parse_ts).ok_or_else(bad)?;
    let to_ms = p.to.as_deref().and_then(parse_ts).ok_or_else(bad)?;
    if to_ms <= from_ms {
        return Err(ApiError::bad_request("to 는 from 보다 뒤여야 합니다."));
    }
    let (from, to) = (fmt_ts(from_ms), fmt_ts(to_ms));
    let rows: Vec<TimelineRow> = sqlx::query_as(
        "SELECT i.id, i.kind, i.title, i.start_at, i.end_at, i.project, i.status, i.work_state, i.parent_id, \
         json_extract(i.facts, '$.active_spans') AS spans, \
         (SELECT json_group_array(name) FROM (SELECT t.name AS name FROM item_tag it JOIN tag t ON t.id = it.tag_id \
          WHERE it.item_pk = i.pk ORDER BY t.name)) AS tags \
         FROM item i WHERE i.kind IN ('block', 'entry') AND i.start_at >= ?1 AND i.start_at < ?2 \
         AND (i.end_at IS NULL OR i.end_at > ?3) AND i.deleted_at IS NULL \
         AND (i.project IS NULL OR i.project NOT IN (SELECT name FROM project_hidden)) ORDER BY i.start_at, i.pk",
    )
    .bind(fmt_ts(from_ms - TIMELINE_LOOKBACK_MS))
    .bind(&to)
    .bind(&from)
    .fetch_all(&state.db.r)
    .await?;

    let mut events: Vec<TimelineEvent> = Vec::with_capacity(rows.len());
    for row in rows {
        let tags: Vec<String> = row.tags.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
        let is_entry = row.kind == "entry";
        let spans: Vec<(String, String)> = row.spans.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        if is_entry && !spans.is_empty() {
            for (idx, (start, end)) in spans.into_iter().enumerate() {
                if start < to && end > from {
                    events.push(TimelineEvent {
                        event_id: format!("{}#{idx}", row.id),
                        item_id: row.id.clone(),
                        kind: row.kind.clone(),
                        title: row.title.clone(),
                        start,
                        end,
                        actual: true,
                        editable: false,
                        project: row.project.clone(),
                        tags: tags.clone(),
                        status: row.status.clone(),
                        work_state: row.work_state.clone(),
                        parent_id: row.parent_id.clone(),
                    });
                }
            }
            continue;
        }
        let end = match row.end_at {
            Some(e) if e > row.start_at => e,
            _ => fmt_ts(parse_ts(&row.start_at).unwrap_or(from_ms) + DEFAULT_EVENT_MS),
        };
        if end <= from {
            continue;
        }
        events.push(TimelineEvent {
            event_id: row.id.clone(),
            item_id: row.id,
            kind: row.kind,
            title: row.title,
            start: row.start_at,
            end,
            actual: false,
            editable: true,
            project: row.project,
            tags,
            status: row.status,
            work_state: row.work_state,
            parent_id: row.parent_id,
        });
    }
    events.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.event_id.cmp(&b.event_id)));
    Ok(json_response(StatusCode::OK, &json!({"events": events})))
}

// ---------------------------------------------------------------------------------------
// Gantt
// ---------------------------------------------------------------------------------------

#[derive(Serialize)]
struct GanttEntry {
    id: String,
    title: String,
    start_at: Option<String>,
    end_at: Option<String>,
    local_date: Option<String>,
    active_minutes: i64,
}

#[derive(Serialize)]
struct GanttTask {
    id: String,
    kind: String,
    code: Option<String>,
    title: String,
    parent_id: Option<String>,
    start_at: Option<String>,
    end_at: Option<String>,
    status: Option<String>,
    progress: Option<i64>,
    project: Option<String>,
    tags: Vec<String>,
    sort_key: Option<f64>,
    work_state: Option<String>,
    actual_minutes: i64,
    entries: Vec<GanttEntry>,
}

#[derive(sqlx::FromRow)]
struct GanttRow {
    id: String,
    kind: String,
    code: Option<String>,
    title: String,
    parent_id: Option<String>,
    start_at: Option<String>,
    end_at: Option<String>,
    status: Option<String>,
    progress: Option<i64>,
    project: Option<String>,
    sort_key: Option<f64>,
    work_state: Option<String>,
    tags: Option<String>,
}

/// `(task id, entry id, title, start_at, end_at, local_date, active_minutes)`
type LoggedEntryRow = (String, String, String, Option<String>, Option<String>, Option<String>, i64);

#[derive(Deserialize)]
pub struct GanttParams {
    project: Option<String>,
}

/// `GET /api/v1/gantt?project=`
pub async fn gantt(State(state): State<AppState>, Query(p): Query<GanttParams>) -> ApiResult<Response> {
    let project: Option<String> = p.project.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(nfc_string);
    let mut conn = state.db.r.acquire().await?;

    let rows: Vec<GanttRow> = sqlx::query_as(
        // Tasks, and whatever else is on the status board (documents, journal entries): the chart
        // shows the board's work over time without anything having to be made for it.
        "SELECT i.id, i.kind, json_extract(i.props, '$.code') AS code, i.title, i.parent_id, i.start_at, i.end_at, i.status, i.progress, \
         i.project, i.sort_key, i.work_state, \
         (SELECT json_group_array(name) FROM (SELECT t.name AS name FROM item_tag it JOIN tag t ON t.id = it.tag_id \
          WHERE it.item_pk = i.pk ORDER BY t.name)) AS tags \
         FROM item i WHERE (i.kind = 'task' OR i.work_state IS NOT NULL) AND i.deleted_at IS NULL AND (?1 IS NULL OR i.project = ?1) \
         AND (?1 IS NOT NULL OR i.project IS NULL OR i.project NOT IN (SELECT name FROM project_hidden)) \
         ORDER BY i.sort_key IS NULL, i.sort_key, i.created_at, i.pk",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?;

    let entry_rows: Vec<LoggedEntryRow> = sqlx::query_as(
        // CROSS JOIN fixes the join order: start from the (few) tasks and follow their
        // links, instead of probing the link table once per journal entry.
        "SELECT l.dst, e.id, e.title, e.start_at, e.end_at, e.local_date, e.active_minutes \
         FROM item t CROSS JOIN link l ON l.dst = t.id AND l.rel = 'logs' CROSS JOIN item e ON e.id = l.src \
         WHERE t.kind = 'task' AND t.deleted_at IS NULL AND (?1 IS NULL OR t.project = ?1) \
         AND e.kind = 'entry' AND e.deleted_at IS NULL \
         ORDER BY e.start_at, e.pk",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_task: HashMap<String, Vec<GanttEntry>> = HashMap::new();
    for (task_id, id, title, start_at, end_at, local_date, active_minutes) in entry_rows {
        by_task.entry(task_id).or_default().push(GanttEntry {
            id,
            title,
            start_at,
            end_at,
            local_date,
            active_minutes,
        });
    }

    let link_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT l.src, l.dst FROM item a CROSS JOIN link l ON l.src = a.id AND l.rel = 'depends_on' CROSS JOIN item b ON b.id = l.dst \
         WHERE a.kind = 'task' AND b.kind = 'task' AND a.deleted_at IS NULL AND b.deleted_at IS NULL \
         AND (?1 IS NULL OR (a.project = ?1 AND b.project = ?1)) ORDER BY l.src, l.dst",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?;

    let tasks: Vec<GanttTask> = rows
        .into_iter()
        .map(|r| {
            let entries = by_task.remove(&r.id).unwrap_or_default();
            GanttTask {
                actual_minutes: entries.iter().map(|e| e.active_minutes).sum(),
                entries,
                tags: r.tags.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default(),
                id: r.id,
                kind: r.kind,
                code: r.code,
                title: r.title,
                parent_id: r.parent_id,
                start_at: r.start_at,
                end_at: r.end_at,
                status: r.status,
                progress: r.progress,
                project: r.project,
                sort_key: r.sort_key,
                work_state: r.work_state,
            }
        })
        .collect();
    let links: Vec<_> = link_rows
        .into_iter()
        .map(|(src, dst)| json!({"src": src, "dst": dst, "rel": "depends_on"}))
        .collect();
    Ok(json_response(StatusCode::OK, &json!({"tasks": tasks, "links": links})))
}
