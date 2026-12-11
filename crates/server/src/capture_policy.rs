//! Which projects the raw hook route records, decided on the server.
//!
//! The app plugin forwards every hook event of every project; the owner controls what is
//! kept here, without touching the laptop:
//! - policy `all` (default): every project is recorded; a project can be switched `off`.
//! - policy `approved_only`: a project seen for the first time is listed as `pending` and
//!   its events are dropped until the owner switches it `on`.
//!
//! A project is identified by its name (the folder name of the project root), so the same
//! repository checked out on two laptops is one project. Deciding about an event costs one
//! read statement ([`lookup`]); a dropped event writes nothing, except the one row that
//! lists a newly seen project as `pending`.
//!
//! The native client (`kjko-workspace-hook`) keeps its own allow-list on the laptop and is
//! not affected by this policy.

use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, now_ms};

pub const POLICY_ALL: &str = "all";
pub const POLICY_APPROVED_ONLY: &str = "approved_only";

/// What to do with an event of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Record,
    /// The owner switched the project off.
    Off,
    /// Policy `approved_only` and the project is not switched on yet.
    Pending,
    /// The owner paused this one session.
    Paused,
}

impl Decision {
    /// Short word for the `X-Kjko-Capture` response header.
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Record => "recorded",
            Decision::Off => "off",
            Decision::Pending => "pending",
            Decision::Paused => "paused",
        }
    }
}

/// Result of [`lookup`].
#[derive(Clone, Debug, PartialEq)]
pub struct Lookup {
    pub decision: Decision,
    /// The project the session belongs to: the one stored with the session when it is
    /// known, else the candidate derived from this event.
    pub project: String,
    /// Project folder stored with a known session.
    pub root: Option<String>,
    /// The session already has a `capture_session` row.
    pub known_session: bool,
    /// The project has a `capture_project` row.
    pub known_project: bool,
}

/// Decide about one event with a single read statement: the session's stored project (or
/// `candidate_project`, under the name the owner renamed it to, for a session not seen before), that project's switch, the session's
/// pause flag and the policy.
pub async fn lookup(db: &Db, session_id: &str, candidate_project: &str) -> Result<Lookup, sqlx::Error> {
    // (session's project, its folder, its pause flag, the project's state, the policy)
    type Row = (Option<String>, Option<String>, Option<i64>, Option<String>, Option<String>, bool);
    let row: Row = sqlx::query_as(
        "SELECT COALESCE(s.project, (SELECT new_name FROM project_alias WHERE old_name = ?2)), s.root, s.paused, p.state,
                (SELECT value FROM capture_setting WHERE key = 'policy'), s.session_id IS NOT NULL
         FROM (SELECT ?1 AS sid) q
         LEFT JOIN capture_session s ON s.session_id = q.sid
         LEFT JOIN capture_project p ON p.name = COALESCE(s.project, (SELECT new_name FROM project_alias WHERE old_name = ?2), ?2)",
    )
    .bind(session_id)
    .bind(candidate_project)
    .fetch_one(&db.r)
    .await?;
    // A project the owner renamed (`project_alias`) is looked up under its new name.
    let (session_project, root, paused, state, policy, known_session) = row;
    let decision = if paused.unwrap_or(0) != 0 {
        Decision::Paused
    } else {
        match state.as_deref() {
            Some("on") => Decision::Record,
            Some("off") => Decision::Off,
            Some(_) => Decision::Pending,
            None if policy.as_deref() == Some(POLICY_APPROVED_ONLY) => Decision::Pending,
            None => Decision::Record,
        }
    };
    Ok(Lookup {
        decision,
        project: session_project.unwrap_or_else(|| candidate_project.to_string()),
        root,
        known_session,
        known_project: state.is_some(),
    })
}

/// List a project the owner has not decided about (first event under `approved_only`).
pub async fn note_pending(db: &Db, project: &str, dir: Option<&str>) -> Result<(), sqlx::Error> {
    let now = fmt_ts(now_ms());
    sqlx::query("INSERT OR IGNORE INTO capture_project (name, state, dir, first_seen_at, updated_at) VALUES (?1, 'pending', ?2, ?3, ?3)")
        .bind(project)
        .bind(dir)
        .bind(now)
        .execute(&db.w)
        .await?;
    Ok(())
}

/// Record that a project is being captured (first recorded event under policy `all`).
pub async fn note_recorded(conn: &mut SqliteConnection, project: &str, dir: Option<&str>) -> Result<(), sqlx::Error> {
    let now = fmt_ts(now_ms());
    sqlx::query("INSERT OR IGNORE INTO capture_project (name, state, dir, first_seen_at, updated_at) VALUES (?1, 'on', ?2, ?3, ?3)")
        .bind(project)
        .bind(dir)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

/// Insert or refresh the row of a recorded session. `seen_at` is the time of the session's
/// latest event (the receive time for live capture, the transcript's time for an import);
/// `last_seen_at` only ever moves forward.
pub async fn touch_session(
    conn: &mut SqliteConnection,
    session_id: &str,
    project: &str,
    root: Option<&str>,
    token_id: Option<i64>,
    seen_at: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO capture_session (session_id, project, root, token_id, first_seen_at, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT (session_id) DO UPDATE SET
            last_seen_at = MAX(last_seen_at, excluded.last_seen_at),
            first_seen_at = MIN(first_seen_at, excluded.first_seen_at),
            token_id = COALESCE(excluded.token_id, token_id),
            root = COALESCE(root, excluded.root)",
    )
    .bind(session_id)
    .bind(project)
    .bind(root)
    .bind(token_id)
    .bind(seen_at)
    .execute(conn)
    .await?;
    Ok(())
}

/// One project in `GET /api/v1/capture`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CaptureProject {
    pub name: String,
    /// `on`, `off` or `pending`.
    pub state: String,
    pub dir: Option<String>,
    pub first_seen_at: String,
    pub updated_at: String,
    /// Recorded sessions of the project and the time of its latest recorded event.
    pub sessions: i64,
    pub last_event_at: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CaptureOverview {
    /// `all` or `approved_only`.
    pub policy: String,
    pub projects: Vec<CaptureProject>,
}

pub async fn policy(db: &Db) -> Result<String, sqlx::Error> {
    let value: Option<String> = sqlx::query_scalar("SELECT value FROM capture_setting WHERE key = 'policy'")
        .fetch_optional(&db.r)
        .await?;
    Ok(match value.as_deref() {
        Some(POLICY_APPROVED_ONLY) => POLICY_APPROVED_ONLY,
        _ => POLICY_ALL,
    }
    .to_string())
}

pub async fn set_policy(db: &Db, policy: &str) -> ApiResult<()> {
    if policy != POLICY_ALL && policy != POLICY_APPROVED_ONLY {
        return Err(ApiError::validation("policy 는 all 또는 approved_only 여야 합니다."));
    }
    sqlx::query("INSERT INTO capture_setting (key, value) VALUES ('policy', ?1) ON CONFLICT (key) DO UPDATE SET value = ?1")
        .bind(policy)
        .execute(&db.w)
        .await?;
    Ok(())
}

/// The columns of [`ProjectRow`], with the rest of the statement appended.
macro_rules! project_select {
    ($tail:literal) => {
        concat!(
            "SELECT p.name, p.state, p.dir, p.first_seen_at, p.updated_at,
                (SELECT COUNT(*) FROM capture_session s WHERE s.project = p.name),
                (SELECT MAX(s.last_seen_at) FROM capture_session s WHERE s.project = p.name)
             FROM capture_project p ",
            $tail
        )
    };
}

type ProjectRow = (String, String, Option<String>, String, String, i64, Option<String>);

fn project_from_row(row: ProjectRow) -> CaptureProject {
    let (name, state, dir, first_seen_at, updated_at, sessions, last_event_at) = row;
    CaptureProject {
        name,
        state,
        dir,
        first_seen_at,
        updated_at,
        sessions,
        last_event_at,
    }
}

/// Projects waiting for a decision first, then the rest by name.
pub async fn overview(db: &Db) -> Result<CaptureOverview, sqlx::Error> {
    let rows: Vec<ProjectRow> = sqlx::query_as(project_select!(
        "ORDER BY CASE p.state WHEN 'pending' THEN 0 ELSE 1 END, p.name COLLATE NOCASE"
    ))
    .fetch_all(&db.r)
    .await?;
    Ok(CaptureOverview {
        policy: policy(db).await?,
        projects: rows.into_iter().map(project_from_row).collect(),
    })
}

pub(crate) fn clean_project_name(name: &str) -> ApiResult<String> {
    let name = nfc_string(name.trim());
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err(ApiError::validation("프로젝트 이름이 올바르지 않습니다."));
    }
    Ok(name)
}

/// Switch a project on or off. A project that was never seen gets a row, so a project can
/// be switched off (or approved) before its first session.
pub async fn set_project(db: &Db, name: &str, state: &str) -> ApiResult<CaptureProject> {
    let name = clean_project_name(name)?;
    if state != "on" && state != "off" {
        return Err(ApiError::validation("state 는 on 또는 off 여야 합니다."));
    }
    let now = fmt_ts(now_ms());
    sqlx::query(
        "INSERT INTO capture_project (name, state, first_seen_at, updated_at) VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (name) DO UPDATE SET state = ?2, updated_at = ?3",
    )
    .bind(&name)
    .bind(state)
    .bind(now)
    .execute(&db.w)
    .await?;
    let row: ProjectRow = sqlx::query_as(project_select!("WHERE p.name = ?1"))
        .bind(&name)
        .fetch_one(&db.r)
        .await?;
    Ok(project_from_row(row))
}

/// Forget the owner's decision about a project; its next event is decided by the policy.
/// Returns false when there was no such project.
pub async fn forget_project(db: &Db, name: &str) -> ApiResult<bool> {
    let name = clean_project_name(name)?;
    let res = sqlx::query("DELETE FROM capture_project WHERE name = ?1")
        .bind(name)
        .execute(&db.w)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// `GET /api/v1/capture`
pub async fn get_capture(State(state): State<AppState>) -> ApiResult<Response> {
    Ok(json_response(StatusCode::OK, &overview(&state.db).await?))
}

#[derive(Deserialize)]
pub struct PolicyBody {
    #[serde(default)]
    policy: String,
}

/// `PUT /api/v1/capture/policy`
pub async fn put_policy(State(state): State<AppState>, ApiJson(body): ApiJson<PolicyBody>) -> ApiResult<Response> {
    set_policy(&state.db, body.policy.trim()).await?;
    Ok(json_response(StatusCode::OK, &overview(&state.db).await?))
}

#[derive(Deserialize)]
pub struct ProjectBody {
    #[serde(default)]
    state: String,
}

/// `PUT /api/v1/capture/projects/{name}`
pub async fn put_project(
    State(state): State<AppState>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<ProjectBody>,
) -> ApiResult<Response> {
    let project = set_project(&state.db, &name, body.state.trim()).await?;
    Ok(json_response(StatusCode::OK, &project))
}

/// `DELETE /api/v1/capture/projects/{name}`
pub async fn delete_project(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    if forget_project(&state.db, &name).await? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(ApiError::NotFound)
    }
}

/// Sessions whose events were dropped lately, kept in memory so that `journal_note` over
/// HTTP can refuse a write-up for them instead of attaching it to another session. Bounded;
/// lost on restart (then the tool falls back as for any unknown session id).
#[derive(Default)]
pub struct DroppedSessions(std::sync::Mutex<std::collections::VecDeque<(String, Decision, String)>>);

impl DroppedSessions {
    const KEEP: usize = 256;

    pub fn note(&self, session_id: &str, decision: Decision, project: &str) {
        let Ok(mut list) = self.0.lock() else { return };
        if let Some(found) = list.iter_mut().find(|(s, _, _)| s == session_id) {
            found.1 = decision;
            return;
        }
        if list.len() >= Self::KEEP {
            list.pop_front();
        }
        list.push_back((session_id.to_string(), decision, project.to_string()));
    }

    pub fn forget(&self, session_id: &str) {
        if let Ok(mut list) = self.0.lock() {
            list.retain(|(s, _, _)| s != session_id);
        }
    }

    /// Why the session's events were dropped and the project it belongs to.
    pub fn find(&self, session_id: &str) -> Option<(Decision, String)> {
        let list = self.0.lock().ok()?;
        list.iter().find(|(s, _, _)| s == session_id).map(|(_, d, p)| (*d, p.clone()))
    }
}
