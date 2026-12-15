//! The project view: `GET /api/v1/projects`, `GET /api/v1/projects/{name}`, the project
//! note and renaming / merging projects.
//!
//! A project is nothing but a name that items carry (`item.project`; for session entries
//! the folder name of the project root). Everything here is computed from the items, the
//! capture tables and, for the session titles, the stored `session_title` events.

use crate::capture_policy::clean_project_name;
use crate::error::{ApiError, ApiResult};
use crate::hook_ingest::ids;
use crate::items::{self, ItemLite, ItemRec, item_cols, item_cols_lite};
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::SqliteConnection;
use std::collections::{BTreeMap, HashMap};
use workspace_core::prompt_topic::first_meaningful_line;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, now_ms};
use workspace_core::{Facts, Kind};

/// Path segment that stands for the items without a project (their name is `""`, which a
/// path cannot carry).
pub const NO_PROJECT_SEGMENT: &str = "~none";
/// `source_ref` prefix of a project's note (a page).
pub const NOTE_REF_PREFIX: &str = "project-note:";
const TOP_FILES: usize = 30;
/// SQL condition (for a query over `item i`) that leaves out the items of hidden projects.
/// The journal, the timetable, the Gantt chart, the board and the search apply it unless a
/// project was asked for by name.
pub const NOT_HIDDEN: &str = " AND (i.project IS NULL OR i.project NOT IN (SELECT name FROM project_hidden))";

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct WorkStates {
    pub planning: i64,
    pub ops: i64,
    pub todo: i64,
    pub doing: i64,
    pub done: i64,
    pub cancelled: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ProjectSummary {
    /// `""` for the items without a project.
    pub name: String,
    /// Items of the project that are not in the trash (what the list returned before the
    /// project view existed; pickers use it).
    pub count: i64,
    pub root: Option<String>,
    pub sessions: i64,
    pub entries: i64,
    pub active_minutes: i64,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    pub capture_state: Option<String>,
    pub work_states: WorkStates,
    pub last_title: Option<String>,
    /// The owner hid the project: the other views leave its items out.
    pub hidden: bool,
}

#[derive(sqlx::FromRow)]
struct SummaryRow {
    name: String,
    count: i64,
    sessions: i64,
    entries: i64,
    active_minutes: i64,
    entry_first: Option<String>,
    entry_last: Option<String>,
    item_first: Option<String>,
    item_last: Option<String>,
    todo: i64,
    doing: i64,
    done: i64,
    cancelled: i64,
    planning: i64,
    ops: i64,
}

/// Summaries of all projects, or of the one named. Ordered by `last_at`, newest first
/// (projects without any time last), then by name.
async fn summaries(conn: &mut SqliteConnection, only: Option<&str>) -> Result<Vec<ProjectSummary>, sqlx::Error> {
    // Day notes belong to a date, not to a project: one without a project does not make
    // the "no project" group exist.
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT COALESCE(i.project, '') AS name, COUNT(*) AS count, \
         COUNT(DISTINCT CASE WHEN i.kind = 'entry' AND i.source = 'claude_code' AND instr(i.source_ref, '#') > 1 \
               THEN substr(i.source_ref, 1, instr(i.source_ref, '#') - 1) END) AS sessions, \
         COALESCE(SUM(i.kind = 'entry'), 0) AS entries, \
         COALESCE(SUM(CASE WHEN i.kind = 'entry' THEN i.active_minutes ELSE 0 END), 0) AS active_minutes, \
         MIN(CASE WHEN i.kind = 'entry' THEN i.start_at END) AS entry_first, \
         MAX(CASE WHEN i.kind = 'entry' THEN COALESCE(i.end_at, i.start_at) END) AS entry_last, \
         MIN(i.created_at) AS item_first, MAX(i.updated_at) AS item_last, \
         COALESCE(SUM(i.work_state = 'todo'), 0) AS todo, COALESCE(SUM(i.work_state = 'doing'), 0) AS doing, \
         COALESCE(SUM(i.work_state = 'done'), 0) AS done, COALESCE(SUM(i.work_state = 'cancelled'), 0) AS cancelled, \
         COALESCE(SUM(i.work_state = 'planning'), 0) AS planning, COALESCE(SUM(i.work_state = 'ops'), 0) AS ops \
         FROM item i WHERE i.deleted_at IS NULL AND (i.project IS NOT NULL OR i.kind <> 'day') \
         AND (?1 IS NULL OR COALESCE(i.project, '') = ?1) GROUP BY 1",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    // The latest entry of each project names what was worked on last; hidden (trivial)
    // entries only when there is nothing else.
    let titles: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, title FROM (SELECT COALESCE(i.project, '') AS name, i.title AS title, ROW_NUMBER() OVER ( \
           PARTITION BY COALESCE(i.project, '') \
           ORDER BY COALESCE(i.status, '') = 'trivial', COALESCE(i.end_at, i.start_at, i.updated_at) DESC, i.pk DESC) AS rn \
         FROM item i WHERE i.kind = 'entry' AND i.deleted_at IS NULL AND (?1 IS NULL OR COALESCE(i.project, '') = ?1)) WHERE rn = 1",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut titles: HashMap<String, String> = titles.into_iter().collect();
    let capture: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, state, dir FROM capture_project WHERE ?1 IS NULL OR name = ?1")
            .bind(only)
            .fetch_all(&mut *conn)
            .await?;
    // The folder the project's latest recorded session ran in.
    let roots: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT project, root, MAX(last_seen_at) FROM capture_session WHERE root IS NOT NULL AND (?1 IS NULL OR project = ?1) GROUP BY project",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut roots: HashMap<String, Option<String>> = roots.into_iter().map(|(p, r, _)| (p, r)).collect();

    let mut out: Vec<ProjectSummary> = rows
        .into_iter()
        .map(|r| ProjectSummary {
            last_title: titles.remove(&r.name),
            hidden: false,
            root: roots.remove(&r.name).flatten(),
            name: r.name,
            count: r.count,
            sessions: r.sessions,
            entries: r.entries,
            active_minutes: r.active_minutes,
            // A project without journal entries (tasks and pages only) is placed by when
            // its items were made and last changed.
            first_at: r.entry_first.or(r.item_first),
            last_at: r.entry_last.or(r.item_last),
            capture_state: None,
            work_states: WorkStates {
                todo: r.todo,
                doing: r.doing,
                done: r.done,
                cancelled: r.cancelled,
                planning: r.planning,
                ops: r.ops,
            },
        })
        .collect();
    for (name, state, dir) in capture {
        match out.iter_mut().find(|p| p.name == name) {
            Some(p) => {
                p.capture_state = Some(state);
                if p.root.is_none() {
                    p.root = dir;
                }
            }
            // A project the capture list knows (switched off, or waiting for approval)
            // that has no item yet.
            None => out.push(ProjectSummary {
                root: roots.remove(&name).flatten().or(dir),
                name,
                count: 0,
                sessions: 0,
                entries: 0,
                active_minutes: 0,
                first_at: None,
                last_at: None,
                capture_state: Some(state),
                work_states: WorkStates::default(),
                last_title: None,
                hidden: false,
            }),
        }
    }
    let hidden: Vec<String> = sqlx::query_scalar("SELECT name FROM project_hidden WHERE ?1 IS NULL OR name = ?1")
        .bind(only)
        .fetch_all(&mut *conn)
        .await?;
    for p in &mut out {
        p.hidden = hidden.contains(&p.name);
    }
    out.sort_by(|a, b| {
        (a.last_at.is_none().cmp(&b.last_at.is_none()))
            .then_with(|| b.last_at.cmp(&a.last_at))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

/// `GET /api/v1/projects`
pub async fn list_projects(State(state): State<AppState>) -> ApiResult<Response> {
    let mut conn = state.db.r.acquire().await?;
    let projects = summaries(&mut conn, None).await?;
    Ok(json_response(StatusCode::OK, &json!({"projects": projects})))
}

#[derive(Serialize, Default)]
struct SessionCounts {
    prompts: usize,
    files: usize,
    commands: usize,
    tests_passed: usize,
    tests_failed: usize,
    commits: usize,
}

#[derive(Serialize)]
struct SessionSummary<'a> {
    session_id: String,
    title: Option<String>,
    summary: Option<String>,
    first_at: Option<String>,
    last_at: Option<String>,
    active_minutes: i64,
    days: Vec<String>,
    origin: &'static str,
    has_narrative: bool,
    counts: SessionCounts,
    branch: Option<String>,
    entries: Vec<ItemLite<'a>>,
}

#[derive(Serialize)]
struct TopFile {
    path: String,
    edits: i64,
    sessions: usize,
}

/// The `## 요약` section of a body the fold rendered.
fn summary_section(body: &str) -> Option<String> {
    let rest = body.strip_prefix("## 요약\n\n")?;
    let text = rest.split("\n\n## ").next().unwrap_or(rest).trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The project name of a path segment.
fn name_from_path(segment: &str) -> ApiResult<String> {
    if segment == NO_PROJECT_SEGMENT {
        return Ok(String::new());
    }
    clean_project_name(segment)
}

/// The stored session titles (`session_title` events of the import) of the given sessions.
async fn session_titles(conn: &mut SqliteConnection, sessions: &[&str]) -> Result<HashMap<String, String>, sqlx::Error> {
    let mut out = HashMap::new();
    for chunk in sessions.chunks(400) {
        let mut qb: sqlx::QueryBuilder<sqlx::Sqlite> =
            sqlx::QueryBuilder::new("SELECT session_id, payload FROM session_event WHERE kind = 'session_title' AND id IN (");
        let mut list = qb.separated(", ");
        for s in chunk {
            list.push_bind(ids::session_title(s));
        }
        qb.push(")");
        let rows: Vec<(String, String)> = qb.build_query_as().fetch_all(&mut *conn).await?;
        for (session, payload) in rows {
            let title = serde_json::from_str::<Value>(&payload)
                .ok()
                .and_then(|p| p.get("title").and_then(Value::as_str).map(|t| t.trim().to_string()))
                .filter(|t| !t.is_empty());
            if let Some(title) = title {
                out.insert(session, title);
            }
        }
    }
    Ok(out)
}

async fn load_note(conn: &mut SqliteConnection, name: &str) -> Result<Option<ItemRec>, sqlx::Error> {
    items::load_by_source_ref(conn, "manual", &format!("{NOTE_REF_PREFIX}{name}")).await
}

/// `GET /api/v1/projects/{name}`
pub async fn get_project(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    let name = name_from_path(&name)?;
    let mut conn = state.db.r.acquire().await?;
    let project = summaries(&mut conn, Some(&name))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)?;

    // Session entries with their facts, oldest first.
    let entries: Vec<ItemRec> = sqlx::query_as(concat!(
        "SELECT ",
        item_cols!(),
        " FROM item i WHERE i.kind = 'entry' AND i.source = 'claude_code' AND COALESCE(i.project, '') = ?1 \
         AND i.deleted_at IS NULL ORDER BY i.start_at, i.pk"
    ))
    .bind(&name)
    .fetch_all(&mut *conn)
    .await?;
    let note = match name.is_empty() {
        true => None,
        false => load_note(&mut conn, &name).await?.filter(|n| n.deleted_at.is_none()),
    };
    // Everything else of the project (tasks, pages, blocks, hand-written journal entries),
    // without bodies.
    let others: Vec<ItemRec> = sqlx::query_as(concat!(
        "SELECT ",
        item_cols_lite!(),
        " FROM item i WHERE COALESCE(i.project, '') = ?1 AND i.deleted_at IS NULL \
         AND NOT (i.kind = 'entry' AND i.source = 'claude_code') AND (i.project IS NOT NULL OR i.kind <> 'day') \
         ORDER BY i.sort_key IS NULL, i.sort_key, i.created_at, i.pk"
    ))
    .bind(&name)
    .fetch_all(&mut *conn)
    .await?;
    let note_id = note.as_ref().map(|n| n.id.as_str());
    let other_items: Vec<ItemLite<'_>> = others
        .iter()
        .filter(|i| Some(i.id.as_str()) != note_id)
        .map(ItemRec::lite)
        .collect();

    // Group the entries by session.
    let mut by_session: BTreeMap<&str, Vec<(&ItemRec, Facts)>> = BTreeMap::new();
    for rec in &entries {
        let Some((session, _)) = rec.source_ref.as_deref().and_then(|r| r.rsplit_once('#')) else {
            continue;
        };
        by_session
            .entry(session)
            .or_default()
            .push((rec, rec.facts_typed().unwrap_or_default()));
    }
    let ids: Vec<&str> = by_session.keys().copied().collect();
    let titles = session_titles(&mut conn, &ids).await?;

    let mut files: HashMap<String, (i64, usize)> = HashMap::new();
    let mut sessions: Vec<SessionSummary<'_>> = Vec::with_capacity(by_session.len());
    for (session_id, days) in by_session {
        let mut counts = SessionCounts::default();
        let mut session_files: HashMap<&str, i64> = HashMap::new();
        let mut origins = (false, false);
        for (_, f) in &days {
            counts.prompts += f.prompts.len();
            counts.commands += f.commands.len();
            counts.tests_passed += f.tests.iter().filter(|t| t.status == "passed").count();
            counts.tests_failed += f.tests.iter().filter(|t| t.status == "failed").count();
            counts.commits += f.git.commits.len();
            for file in &f.files {
                *session_files.entry(file.path.as_str()).or_default() += file.edits;
            }
            match f.origin.as_str() {
                "import" => origins.1 = true,
                "mixed" => origins = (true, true),
                _ => origins.0 = true,
            }
        }
        counts.files = session_files.len();
        for (path, edits) in session_files {
            let slot = files.entry(path.to_string()).or_default();
            slot.0 += edits;
            slot.1 += 1;
        }
        let narrated = days.iter().rev().find(|(_, f)| f.has_narrative);
        // The session's own name; or else the title of its latest written-up day; or else
        // of its first day.
        let title = titles
            .get(session_id)
            .cloned()
            .or_else(|| narrated.or(days.first()).map(|(rec, _)| rec.title.clone()))
            .filter(|t| !t.is_empty());
        let summary = narrated
            .and_then(|(rec, _)| summary_section(rec.rendered_md.as_deref().unwrap_or(&rec.body_md)))
            .or_else(|| {
                first_meaningful_line(
                    days.iter()
                        .flat_map(|(_, f)| f.prompts.iter().filter(|p| p.may_title()).map(|p| p.text.as_str())),
                )
                .map(|l| l.into_owned())
            });
        sessions.push(SessionSummary {
            session_id: session_id.to_string(),
            title,
            summary,
            first_at: days.iter().filter_map(|(r, _)| r.start_at.clone()).min(),
            last_at: days
                .iter()
                .filter_map(|(r, _)| r.end_at.clone().or_else(|| r.start_at.clone()))
                .max(),
            active_minutes: days.iter().map(|(r, _)| r.active_minutes).sum(),
            days: days.iter().filter_map(|(r, _)| r.local_date.clone()).collect(),
            origin: match origins {
                (true, true) => "mixed",
                (false, true) => "import",
                _ => "live",
            },
            has_narrative: narrated.is_some(),
            counts,
            branch: days.iter().rev().find_map(|(_, f)| f.git.branch.clone()),
            entries: days.iter().map(|(r, _)| r.lite()).collect(),
        });
    }
    sessions.sort_by(|a, b| b.last_at.cmp(&a.last_at).then_with(|| a.session_id.cmp(&b.session_id)));

    let mut top_files: Vec<TopFile> = files
        .into_iter()
        .map(|(path, (edits, sessions))| TopFile { path, edits, sessions })
        .collect();
    top_files.sort_by(|a, b| {
        b.edits
            .cmp(&a.edits)
            .then_with(|| b.sessions.cmp(&a.sessions))
            .then_with(|| a.path.cmp(&b.path))
    });
    top_files.truncate(TOP_FILES);

    Ok(json_response(
        StatusCode::OK,
        &json!({"project": project, "sessions": sessions, "items": other_items, "top_files": top_files, "note": note}),
    ))
}

#[derive(serde::Deserialize)]
pub struct NoteBody {
    #[serde(default)]
    body_md: String,
}

/// `PUT /api/v1/projects/{name}/note`: create the project's note or replace its text.
pub async fn put_note(State(state): State<AppState>, Path(name): Path<String>, ApiJson(body): ApiJson<NoteBody>) -> ApiResult<Response> {
    let name = clean_project_name(&name)?;
    if name == NO_PROJECT_SEGMENT {
        return Err(ApiError::validation("프로젝트가 없는 항목에는 메모를 둘 수 없습니다."));
    }
    let mut tx = state.db.begin().await?;
    let rec = match load_note(&mut tx, &name).await? {
        Some(mut old) => {
            if old.deleted_at.is_some() {
                // The note was thrown away: writing it again brings it back (its history
                // stays with it).
                old.updated_at = items::next_stamp(Some(&old.updated_at));
                old.deleted_at = None;
                items::update_item(&mut tx, &mut old, false).await?;
            }
            let mut patch = Map::new();
            patch.insert("body_md".to_string(), Value::String(body.body_md));
            items::patch_item_tx(&mut tx, &state.cfg, &old.id, &patch, None, "user").await?
        }
        None => {
            let mut rec = ItemRec::blank(Kind::Page);
            rec.title = format!("{name} 프로젝트 메모");
            rec.body_md = nfc_string(&body.body_md);
            rec.project = Some(name.clone());
            rec.source_ref = Some(format!("{NOTE_REF_PREFIX}{name}"));
            let now = fmt_ts(now_ms());
            rec.created_at = now.clone();
            rec.updated_at = now;
            items::insert_item(&mut tx, &mut rec).await?;
            if !rec.body_md.is_empty() {
                items::sync_mentions(&mut tx, &rec).await?;
            }
            rec
        }
    };
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}

#[derive(serde::Deserialize)]
pub struct HiddenBody {
    hidden: bool,
}

/// `PUT /api/v1/projects/{name}/hidden`: hide a project from the other views, or show it again.
pub async fn put_hidden(State(state): State<AppState>, Path(name): Path<String>, ApiJson(body): ApiJson<HiddenBody>) -> ApiResult<Response> {
    let name = clean_project_name(&name)?;
    if name == NO_PROJECT_SEGMENT {
        return Err(ApiError::validation("프로젝트가 없는 항목은 숨길 수 없습니다."));
    }
    let mut tx = state.db.begin().await?;
    let mut project = summaries(&mut tx, Some(&name)).await?.into_iter().next().ok_or(ApiError::NotFound)?;
    if body.hidden {
        sqlx::query("INSERT INTO project_hidden (name, hidden_at) VALUES (?1, ?2) ON CONFLICT (name) DO NOTHING")
            .bind(&name)
            .bind(fmt_ts(now_ms()))
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM project_hidden WHERE name = ?1")
            .bind(&name)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    project.hidden = body.hidden;
    Ok(json_response(StatusCode::OK, &json!({"project": project})))
}

#[derive(serde::Deserialize)]
pub struct RenameBody {
    #[serde(default)]
    to: String,
}

/// What a rename did.
#[derive(Debug, PartialEq)]
pub struct Renamed {
    /// Items whose project changed.
    pub items: usize,
    /// Sessions folded again under the new name.
    pub sessions: usize,
    /// The new name existed already: the two projects are one now.
    pub merged: bool,
}

/// Rename a project, or merge it into an existing one: every item of `from` moves to `to`
/// (with a revision each), the capture rows follow, and `from` becomes an alias, so that
/// sessions which still report the old name land on the new one.
pub async fn rename_tx(conn: &mut SqliteConnection, cfg: &crate::config::Config, from: &str, to: &str) -> ApiResult<Renamed> {
    let known: Option<i64> = sqlx::query_scalar(
        "SELECT 1 WHERE EXISTS (SELECT 1 FROM item WHERE project = ?1) OR EXISTS (SELECT 1 FROM capture_project WHERE name = ?1) \
         OR EXISTS (SELECT 1 FROM capture_session WHERE project = ?1)",
    )
    .bind(from)
    .fetch_optional(&mut *conn)
    .await?;
    if known.is_none() {
        return Err(ApiError::NotFound);
    }
    let merged: Option<i64> = sqlx::query_scalar(
        "SELECT 1 WHERE EXISTS (SELECT 1 FROM item WHERE project = ?1 AND deleted_at IS NULL) OR EXISTS (SELECT 1 FROM capture_project WHERE name = ?1)",
    )
    .bind(to)
    .fetch_optional(&mut *conn)
    .await?;
    let now = fmt_ts(now_ms());

    // The alias first: the re-fold below reads it. Aliases that pointed at the old name
    // follow it, and the new name itself is no alias (any more).
    sqlx::query("UPDATE project_alias SET new_name = ?2 WHERE new_name = ?1")
        .bind(from)
        .bind(to)
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO project_alias (old_name, new_name, created_at) VALUES (?1, ?2, ?3) ON CONFLICT (old_name) DO UPDATE SET new_name = ?2, created_at = ?3")
        .bind(from)
        .bind(to)
        .bind(&now)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM project_alias WHERE old_name = ?1 OR old_name = new_name")
        .bind(to)
        .execute(&mut *conn)
        .await?;

    // The note: it becomes the note of the new name, unless that one has a note already
    // (then it stays as an ordinary page of the project).
    if let Some(note) = load_note(conn, from).await? {
        let taken = load_note(conn, to).await?.is_some();
        sqlx::query("UPDATE item SET source_ref = ?2 WHERE pk = ?1")
            .bind(note.pk)
            .bind((!taken).then(|| format!("{NOTE_REF_PREFIX}{to}")))
            .execute(&mut *conn)
            .await?;
    }

    // The items, the trash included (a restored item must not bring the old name back).
    let recs: Vec<ItemRec> = sqlx::query_as(concat!("SELECT ", item_cols!(), " FROM item i WHERE i.project = ?1"))
        .bind(from)
        .fetch_all(&mut *conn)
        .await?;
    let mut sessions: Vec<String> = Vec::new();
    for old in &recs {
        let mut rec = old.clone();
        rec.project = Some(to.to_string());
        rec.updated_at = items::next_stamp(Some(&old.updated_at));
        items::write_rev(conn, old, "user", &rec.updated_at).await?;
        items::update_item(conn, &mut rec, false).await?;
        if old.source == "claude_code"
            && let Some((session, _)) = old.source_ref.as_deref().and_then(|r| r.rsplit_once('#'))
            && !sessions.iter().any(|s| s == session)
        {
            sessions.push(session.to_string());
        }
    }

    // Capture: the owner's decision about the new name stands when there is one.
    sqlx::query("UPDATE OR IGNORE capture_project SET name = ?2 WHERE name = ?1")
        .bind(from)
        .bind(to)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM capture_project WHERE name = ?1")
        .bind(from)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE capture_session SET project = ?2 WHERE project = ?1")
        .bind(from)
        .bind(to)
        .execute(&mut *conn)
        .await?;

    // Hidden: a renamed project stays hidden; merged into another one, that one's choice stands.
    if merged.is_none() {
        sqlx::query("UPDATE OR IGNORE project_hidden SET name = ?2 WHERE name = ?1")
            .bind(from)
            .bind(to)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query("DELETE FROM project_hidden WHERE name = ?1")
        .bind(from)
        .execute(&mut *conn)
        .await?;

    // The facts of the session entries name the project too.
    for session in &sessions {
        crate::ingest::refold_session(conn, cfg, session).await?;
    }
    Ok(Renamed {
        items: recs.len(),
        sessions: sessions.len(),
        merged: merged.is_some(),
    })
}

/// `POST /api/v1/projects/{name}/rename`
pub async fn rename_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<RenameBody>,
) -> ApiResult<Response> {
    let from = clean_project_name(&name)?;
    let to = clean_project_name(&body.to).map_err(|_| ApiError::validation("to: 새 프로젝트 이름이 올바르지 않습니다."))?;
    if from == NO_PROJECT_SEGMENT || to == NO_PROJECT_SEGMENT {
        return Err(ApiError::validation("이 이름은 프로젝트 이름으로 쓸 수 없습니다."));
    }
    let mut tx = state.db.begin().await?;
    let renamed = if from == to {
        Renamed {
            items: 0,
            sessions: 0,
            merged: false,
        }
    } else {
        rename_tx(&mut tx, &state.cfg, &from, &to).await?
    };
    let project = summaries(&mut tx, Some(&to)).await?.into_iter().next().ok_or(ApiError::NotFound)?;
    tx.commit().await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({"project": project, "moved": renamed.items, "merged": renamed.merged}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_section_is_read_from_a_folded_body() {
        assert_eq!(
            summary_section("## 요약\n\n잠금 추가\n둘째 줄\n\n## 한 일\n\n- a\n").as_deref(),
            Some("잠금 추가\n둘째 줄")
        );
        assert_eq!(summary_section("## 요약\n\n한 줄\n").as_deref(), Some("한 줄"));
        assert_eq!(summary_section("## 테스트\n\n- a\n"), None);
        assert_eq!(summary_section(""), None);
    }
}
