//! Raw hook ingest: `POST /api/v1/ingest/claude-code/hook`.
//!
//! The app plugin has no program of its own: its hooks run `curl`, which posts the hook
//! input exactly as Claude Code wrote it. This route maps that input to the contract's
//! events with the same code the native client uses (`workspace_core::hook_event_mapping`),
//! stores them and folds the session, like the batch route in `ingest.rs`.
//!
//! The response body is hook output: for `SessionStart` a JSON object that adds one short
//! paragraph to Claude's context, for every other event nothing. A request that carries
//! nothing to record (unknown event, no session id, project switched off) is still `200`
//! with an empty body, so a hook never shows an error for it. `X-Worktrail-Capture` says what
//! happened.
//!
//! What this route cannot know (the native client reads it from the working tree): the
//! commit and branch at session start, `git status` at each stop, and whether the folder is
//! a git repository at all. Commits are taken from the output of committing commands.
//!
//! Event ids are derived from the input, so sending the same hook input again stores
//! nothing new, and the transcript import (`transcript_import.rs`) arrives at the same ids
//! for the same tool call or prompt. See [`ids`].

use crate::capture_policy::{self, Decision};
use crate::error::{ApiError, ApiResult};
use crate::ingest;
use crate::router::{AppState, json_response};
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use std::sync::LazyLock;
use workspace_core::hook_event_mapping::{self as mapping, Ctx, Head, HookEvent, ToolEvent, str_field};
use workspace_core::journal_tool;
use workspace_core::redact::Redactor;
use workspace_core::time::{fmt_ts, now_ms};
use workspace_core::{SessionEvent, event_kind};

/// Optional request header: the folder the session was started in (`CLAUDE_PROJECT_DIR`).
/// Without it the `cwd` of the hook input names the project, which changes when Claude
/// changes directory before the first recorded event.
pub const PROJECT_DIR_HEADER: &str = "x-worktrail-project-dir";
/// The same header as plugins installed before the rename send it.
const EARLIER_PROJECT_DIR_HEADER: &str = "x-kjko-project-dir";
/// Response header: `recorded`, `duplicate`, `ignored`, `off`, `pending` or `paused`.
pub const CAPTURE_HEADER: &str = "x-worktrail-capture";

/// Largest hook input accepted.
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

pub static REDACTOR: LazyLock<Redactor> = LazyLock::new(|| Redactor::new::<&str>(&[]).0);

/// Deterministic event ids.
///
/// An id is the first 128 bits of a SHA-256 over what identifies the real event, so the
/// same event gets the same id however often and by whichever route it arrives:
/// - a tool call: its `tool_use_id` (unique on its own, so the session id is left out; a
///   transcript that repeats lines of an earlier session cannot store them twice);
/// - a prompt: its `prompt_id`;
/// - the first start of a session: the session id.
///
/// Events without an id of their own (compaction, session end, a prompt or tool call whose
/// id is missing) use the session id, what the event says and the minute it arrived in; the
/// caller also looks for the id of the minute before, so a retry across a minute boundary
/// is still recognised.
pub mod ids {
    use sha2::{Digest, Sha256};

    pub const BUCKET_MS: i64 = 60_000;

    pub fn digest(parts: &[&str]) -> String {
        let mut h = Sha256::new();
        for p in parts {
            h.update((p.len() as u64).to_be_bytes());
            h.update(p.as_bytes());
        }
        let out = h.finalize();
        out.iter().take(16).map(|b| format!("{b:02x}")).collect()
    }

    pub fn tool(tool_use_id: &str) -> String {
        format!("t{}", digest(&["tool", tool_use_id]))
    }

    /// `nth` is 0 for the prompt itself; a transcript that shows several human messages
    /// under one prompt id numbers the later ones.
    pub fn prompt(prompt_id: &str, nth: usize) -> String {
        if nth == 0 {
            format!("p{}", digest(&["prompt", prompt_id]))
        } else {
            format!("p{}", digest(&["prompt", prompt_id, &nth.to_string()]))
        }
    }

    pub fn first_start(session_id: &str) -> String {
        format!("s{}", digest(&["start", session_id]))
    }

    pub fn stop(session_id: &str, prompt_id: &str, message: &str) -> String {
        format!("e{}", digest(&["stop", session_id, prompt_id, message]))
    }

    /// One per session: a later title replaces the stored one.
    pub fn session_title(session_id: &str) -> String {
        format!("h{}", digest(&["title", session_id]))
    }

    pub fn narrative(session_id: &str, payload: &str) -> String {
        format!("n{}", digest(&["narrative", session_id, payload]))
    }

    /// Id of an event known only by what it says (`what`) and roughly when (`bucket`).
    pub fn bucketed(session_id: &str, kind: &str, what: &str, bucket: i64) -> String {
        format!("b{}", digest(&[session_id, kind, what, &bucket.to_string()]))
    }

    /// Id of an event read from a transcript line that has a `uuid` but no counterpart id
    /// in hook input.
    pub fn transcript_line(session_id: &str, kind: &str, uuid: &str) -> String {
        format!("i{}", digest(&[session_id, kind, uuid]))
    }
}

/// An event to store, with the alternative id a retry in the next minute would have had.
struct Pending {
    event: SessionEvent,
    earlier_id: Option<String>,
}

fn event(id: String, ts_ms: i64, kind: &str, payload: impl serde::Serialize) -> SessionEvent {
    SessionEvent {
        id,
        ts: fmt_ts(ts_ms),
        kind: kind.to_string(),
        payload: serde_json::to_value(payload).unwrap_or(Value::Null),
    }
}

fn bucketed(session_id: &str, kind: &str, what: &str, now: i64, ev_kind: &str, payload: impl serde::Serialize) -> Pending {
    let bucket = now.div_euclid(ids::BUCKET_MS);
    Pending {
        event: event(ids::bucketed(session_id, kind, what, bucket), now, ev_kind, payload),
        earlier_id: Some(ids::bucketed(session_id, kind, what, bucket - 1)),
    }
}

fn exact(id: String, now: i64, ev_kind: &str, payload: impl serde::Serialize) -> Pending {
    Pending {
        event: event(id, now, ev_kind, payload),
        earlier_id: None,
    }
}

fn tool_pending(session_id: &str, input: &Value, tool: ToolEvent, now: i64) -> Pending {
    let (kind, payload) = match tool {
        ToolEvent::FileEdit(p) => (event_kind::FILE_EDIT, serde_json::to_value(p)),
        ToolEvent::Bash(p) => (event_kind::BASH, serde_json::to_value(p)),
        ToolEvent::BashFailed(p) => (event_kind::BASH_FAILED, serde_json::to_value(p)),
        ToolEvent::Topic(p) => (event_kind::TOPIC, serde_json::to_value(p)),
    };
    let payload = payload.unwrap_or(Value::Null);
    match str_field(input, "tool_use_id").map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => exact(ids::tool(id), now, kind, payload),
        None => {
            let what = ids::digest(&[
                str_field(input, "tool_name").unwrap_or(""),
                &input.get("tool_input").map(Value::to_string).unwrap_or_default(),
            ]);
            bucketed(session_id, "tool", &what, now, kind, payload)
        }
    }
}

/// Map one hook input to the events it stands for (none for an event that says nothing).
fn map_events(session_id: &str, hook: HookEvent, input: &Value, ctx: &Ctx, known_session: bool, now: i64) -> Vec<Pending> {
    let mut out: Vec<Pending> = Vec::new();
    let no_head = Head::default();
    let prompt_id = str_field(input, "prompt_id").map(str::trim).filter(|s| !s.is_empty());

    if !known_session && hook != HookEvent::SessionStart {
        // The first thing seen of this session is not its start (the server was out of
        // reach then, or the project was switched on later): open it here.
        let mut start = mapping::session_start(input, ctx, &no_head, false);
        start.source = "mid_session".to_string();
        out.push(exact(ids::first_start(session_id), now - 1, event_kind::SESSION_START, start));
    }

    match hook {
        HookEvent::SessionStart => {
            let p = mapping::session_start(input, ctx, &no_head, false);
            if p.source == "startup" {
                out.push(exact(ids::first_start(session_id), now, event_kind::SESSION_START, p));
            } else {
                // resume, clear, compact: can happen many times in one session.
                let what = p.source.clone();
                out.push(bucketed(session_id, "start", &what, now, event_kind::SESSION_START, p));
            }
        }
        HookEvent::UserPromptSubmit => {
            if let Some(p) = mapping::prompt(input, ctx) {
                match prompt_id {
                    Some(id) => out.push(exact(ids::prompt(id, 0), now, event_kind::PROMPT, p)),
                    None => {
                        let what = ids::digest(&[&p.text]);
                        out.push(bucketed(session_id, "prompt", &what, now, event_kind::PROMPT, p));
                    }
                }
            }
        }
        HookEvent::PostToolUse => {
            if let Some(tool) = mapping::post_tool_use(input, ctx) {
                out.push(tool_pending(session_id, input, tool, now));
            }
        }
        HookEvent::PostToolUseFailure => {
            if let Some(tool) = mapping::post_tool_use_failure(input, ctx) {
                out.push(tool_pending(session_id, input, tool, now));
            }
        }
        HookEvent::PreCompact => {
            let trigger = str_field(input, "trigger").unwrap_or("");
            let payload = if trigger.is_empty() {
                json!({})
            } else {
                json!({"trigger": trigger})
            };
            out.push(bucketed(session_id, "compact", trigger, now, event_kind::COMPACT, payload));
        }
        HookEvent::Stop => {
            let p = mapping::stop(input, ctx, &no_head, Vec::new(), Vec::new());
            match (prompt_id, p.last_assistant_message.as_deref()) {
                (None, None) => out.push(bucketed(session_id, "stop", "", now, event_kind::STOP, p)),
                (pid, msg) => {
                    let id = ids::stop(session_id, pid.unwrap_or(""), msg.unwrap_or(""));
                    out.push(exact(id, now, event_kind::STOP, p));
                }
            }
        }
        HookEvent::SessionEnd => {
            let p = mapping::session_end(input);
            let what = p.reason.clone().unwrap_or_default();
            out.push(bucketed(session_id, "end", &what, now, event_kind::SESSION_END, p));
        }
    }
    out
}

fn empty_ok(outcome: &'static str) -> Response {
    let mut resp = Response::new(Body::empty());
    resp.headers_mut().insert(CAPTURE_HEADER, HeaderValue::from_static(outcome));
    resp
}

fn hook_output(outcome: &'static str, context: String) -> Response {
    let mut resp = json_response(
        StatusCode::OK,
        &json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": context}}),
    );
    resp.headers_mut().insert(CAPTURE_HEADER, HeaderValue::from_static(outcome));
    resp
}

/// What Claude is told at the start of a session whose events are not kept, so it does not
/// write a journal note that would have nowhere to go.
fn not_recording_hint(decision: Decision, project: &str, session_id: &str) -> String {
    let why = match decision {
        Decision::Off => "작업 기록이 꺼져 있습니다",
        Decision::Pending => "아직 작업 기록을 승인하지 않았습니다",
        Decision::Paused | Decision::Record => "작업 기록을 잠시 멈췄습니다",
    };
    format!(
        "worktrail 업무일지: 이 프로젝트({project})는 {why} (세션 ID: {session_id}). 이 세션에서는 {tool}를 호출하지 마세요.",
        tool = journal_tool::tool_names_for_hint()
    )
}

/// The folder that names the project: the header when the client sent a usable one, else
/// the `cwd` of the hook input.
fn project_dir<'a>(headers: &'a HeaderMap, input: &'a Value) -> Option<&'a str> {
    let from_header = headers
        .get(PROJECT_DIR_HEADER)
        .or_else(|| headers.get(EARLIER_PROJECT_DIR_HEADER))
        .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
        .map(str::trim)
        // An unexpanded `${CLAUDE_PROJECT_DIR}` means the variable was not set.
        .filter(|v| !v.is_empty() && !v.contains("${"));
    from_header.or_else(|| str_field(input, "cwd").map(str::trim).filter(|v| !v.is_empty()))
}

/// `POST /api/v1/ingest/claude-code/hook`
pub async fn raw_hook(State(state): State<AppState>, parts: axum::http::request::Parts, body: Bytes) -> ApiResult<Response> {
    let headers = &parts.headers;
    let token_id = parts.extensions.get::<crate::auth::TokenId>().map(|t| t.0);
    let input: Value = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(format!("훅 입력을 읽을 수 없습니다: {e}")))?;
    let Some(hook) = str_field(&input, "hook_event_name").and_then(HookEvent::parse) else {
        return Ok(empty_ok("ignored"));
    };
    let Some(session_id) = str_field(&input, "session_id").and_then(|s| ingest::valid_session_id(s).ok()) else {
        return Ok(empty_ok("ignored"));
    };

    let dir = project_dir(headers, &input);
    let candidate_root = dir.map(mapping::project_root_text);
    let candidate = candidate_root
        .as_deref()
        .and_then(mapping::base_name)
        .unwrap_or_else(|| "unknown".to_string());

    let found = capture_policy::lookup(&state.db, session_id, &candidate).await?;
    if found.decision != Decision::Record {
        if found.decision == Decision::Pending && !found.known_project {
            capture_policy::note_pending(&state.db, &found.project, candidate_root.as_deref()).await?;
        }
        state.dropped.note(session_id, found.decision, &found.project);
        return Ok(if hook == HookEvent::SessionStart {
            hook_output(
                found.decision.as_str(),
                not_recording_hint(found.decision, &found.project, session_id),
            )
        } else {
            empty_ok(found.decision.as_str())
        });
    }

    let root = found.root.clone().or(candidate_root).unwrap_or_default();
    let home = mapping::home_from_transcript(&input).or_else(|| mapping::home_from_path_text(&root));
    let now = now_ms();
    // In a block: the mapping context is not `Send` and must be gone before the next await.
    let pending = {
        let rel_path = |cwd: Option<&str>, file: &str| mapping::rel_path_text(&root, home.as_deref(), cwd, file);
        let ctx = Ctx {
            project: &found.project,
            redactor: &REDACTOR,
            rel_path: &rel_path,
        };
        map_events(session_id, hook, &input, &ctx, found.known_session, now)
    };
    // The hooks send every tool call (what to keep is decided here); one that maps to no
    // event (a file read, a search) writes nothing, not even the session's last-seen time.
    if pending.is_empty() && matches!(hook, HookEvent::PostToolUse | HookEvent::PostToolUseFailure) {
        return Ok(empty_ok("ignored"));
    }

    let mut tx = state.db.begin().await?;
    let mut fresh: Vec<SessionEvent> = Vec::with_capacity(pending.len());
    for p in pending {
        if let Some(earlier) = &p.earlier_id {
            let seen: Option<i64> = sqlx::query_scalar("SELECT 1 FROM session_event WHERE id = ?1")
                .bind(earlier)
                .fetch_optional(&mut *tx)
                .await?;
            if seen.is_some() {
                continue;
            }
        }
        fresh.push(p.event);
    }
    let (accepted, _) = ingest::store_events(&mut tx, session_id, fresh).await?;
    if !found.known_project {
        capture_policy::note_recorded(&mut tx, &found.project, Some(&root).filter(|r| !r.is_empty()).map(String::as_str)).await?;
    }
    capture_policy::touch_session(
        &mut tx,
        session_id,
        &found.project,
        Some(&root).filter(|r| !r.is_empty()).map(String::as_str),
        token_id,
        &fmt_ts(now),
    )
    .await?;
    if accepted > 0 {
        ingest::refold_session(&mut tx, &state.cfg, session_id).await?;
    }
    tx.commit().await?;
    if !found.known_session {
        state.dropped.forget(session_id);
    }

    let outcome = if accepted > 0 { "recorded" } else { "duplicate" };
    Ok(if hook == HookEvent::SessionStart {
        hook_output(outcome, journal_tool::session_hint(false, session_id))
    } else {
        empty_ok(outcome)
    })
}
