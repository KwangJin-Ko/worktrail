//! One-time import of past sessions: `POST /api/v1/ingest/claude-code/transcript`.
//!
//! The body is a Claude Code transcript file as it lies on disk (JSON lines, optionally
//! gzip-compressed). It is read as it arrives, line by line (`transcript_parse.rs`), turned
//! into the same contract events live capture produces, and folded, so the entries land on
//! the days the work really happened.
//!
//! Importing is safe to repeat and to mix with live capture:
//! - a tool call and a prompt get the same event id here as from the hooks
//!   (`hook_ingest::ids`), so whichever arrived first is kept and the other is a duplicate;
//! - events without such an id (the end of a turn, a compaction, a prompt without a prompt
//!   id, the end of the session) are left out when live capture stored one of the same kind
//!   (for a prompt: with the same text) within [`NEAR_MS`] of them;
//! - everything else is new: the import fills what live capture missed;
//! - the session's title is one `session_title` event per session with a fixed id. It is
//!   the one thing an import replaces: importing a file again after the session was renamed
//!   updates the title (and importing a file that was imported before titles were read adds
//!   the title and nothing else).
//!
//! Imported events carry `"imported": true` in their payload; the fold reports it as
//! `facts.origin` (`import`, or `mixed` when a day has both).
//!
//! The capture policy (`all` / `approved_only`) is not applied: an import is a deliberate
//! act of the owner. A project the owner switched `off` and a session the owner paused are
//! still respected unless the request says `force=1`.
//!
//! Authentication: an API token, or an upload ticket ([`create_ticket`]) that is valid for
//! this route alone.

use crate::auth;
use crate::capture_policy::{self, Decision};
use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::hook_ingest::{REDACTOR, ids};
use crate::ingest;
use crate::router::{AppState, json_response};
use crate::transcript_parse::{DraftKind, LineStats, ParsedSession, TranscriptParser};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use flate2::write::MultiGzDecoder;
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Write;
use std::time::Instant;
use workspace_core::hook_event_mapping as mapping;
use workspace_core::time::{fmt_ts, now_ms, parse_ts};
use workspace_core::{PromptPayload, SessionEvent, event_kind};

/// Largest request body (as sent, compressed or not).
pub const MAX_BODY_BYTES: u64 = 512 * 1024 * 1024;
/// Largest transcript after decompression.
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// A longer line is skipped without being read.
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;
/// How close a live event must be to make an imported one of the same kind redundant.
pub const NEAR_MS: i64 = 5 * 60 * 1000;

pub const TICKET_PREFIX: &str = "wtimp_";
pub const TICKET_TTL_MS: i64 = 15 * 60 * 1000;

// ---------------------------------------------------------------------------------------
// Upload tickets
// ---------------------------------------------------------------------------------------

/// Create an upload ticket: a secret that is accepted by the transcript import route only,
/// for [`TICKET_TTL_MS`]. Returns the ticket and when it expires. Only its hash is stored.
pub async fn create_ticket(db: &Db, token_id: Option<i64>) -> Result<(String, String), sqlx::Error> {
    let now = now_ms();
    let ticket = format!("{TICKET_PREFIX}{}", auth::random_hex(24));
    let expires = fmt_ts(now + TICKET_TTL_MS);
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM import_ticket WHERE expires_at <= ?1")
        .bind(fmt_ts(now))
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO import_ticket (ticket_hash, token_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)")
        .bind(auth::sha256_hex(ticket.as_bytes()))
        .bind(token_id)
        .bind(fmt_ts(now))
        .bind(&expires)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((ticket, expires))
}

/// Who is uploading: `Ok(token id)` for a valid API token or an unexpired ticket.
async fn uploader(db: &Db, headers: &HeaderMap) -> ApiResult<Option<i64>> {
    let Some(secret) = auth::bearer_token(headers) else {
        return Err(ApiError::Unauthorized);
    };
    if secret.starts_with(TICKET_PREFIX) {
        let row: Option<(Option<i64>,)> = sqlx::query_as("SELECT token_id FROM import_ticket WHERE ticket_hash = ?1 AND expires_at > ?2")
            .bind(auth::sha256_hex(secret.as_bytes()))
            .bind(fmt_ts(now_ms()))
            .fetch_optional(&db.r)
            .await?;
        return row.map(|(id,)| id).ok_or(ApiError::Unauthorized);
    }
    match auth::token_id(db, secret).await? {
        Some(id) => Ok(Some(id)),
        None => Err(ApiError::Unauthorized),
    }
}

// ---------------------------------------------------------------------------------------
// Reading the body
// ---------------------------------------------------------------------------------------

/// Splits the text into lines as it arrives and hands each to the parser.
struct LineFeeder {
    parser: TranscriptParser<'static>,
    line: Vec<u8>,
    /// The current line outgrew the limit; drop bytes until its end.
    skipping: bool,
    bytes: u64,
}

impl LineFeeder {
    fn end_line(&mut self, tail: &[u8]) {
        if self.skipping {
            self.skipping = false;
            self.parser.skip_oversized();
        } else if self.line.is_empty() {
            self.parser.feed(tail);
        } else {
            self.line.extend_from_slice(tail);
            self.parser.feed(&self.line);
            self.line.clear();
        }
    }

    fn push(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        self.bytes += chunk.len() as u64;
        if self.bytes > MAX_TEXT_BYTES {
            return Err(std::io::Error::other("too large"));
        }
        let mut rest = chunk;
        while let Some(pos) = rest.iter().position(|b| *b == b'\n') {
            self.end_line(&rest[..pos]);
            rest = &rest[pos + 1..];
        }
        if !self.skipping {
            if self.line.len() + rest.len() > MAX_LINE_BYTES {
                self.line = Vec::new();
                self.skipping = true;
            } else {
                self.line.extend_from_slice(rest);
            }
        }
        Ok(())
    }

    fn finish(mut self) -> (Vec<ParsedSession>, LineStats) {
        if self.skipping || !self.line.is_empty() {
            self.end_line(&[]);
        }
        self.parser.finish()
    }
}

impl Write for LineFeeder {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.push(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum Sink {
    Plain(Box<LineFeeder>),
    Gzip(Box<MultiGzDecoder<LineFeeder>>),
}

fn too_large() -> ApiError {
    ApiError::TooLarge("대화 기록 파일이 너무 큽니다.".to_string())
}

fn sink_error(e: std::io::Error) -> ApiError {
    if e.to_string() == "too large" {
        too_large()
    } else {
        ApiError::bad_request(format!("압축된 본문을 풀 수 없습니다: {e}"))
    }
}

/// Read the whole body through the parser.
async fn read_body(body: Body, fallback_session: Option<String>) -> ApiResult<(Vec<ParsedSession>, LineStats, u64)> {
    let mut body = body;
    let feeder = LineFeeder {
        parser: TranscriptParser::new(&REDACTOR, fallback_session),
        line: Vec::new(),
        skipping: false,
        bytes: 0,
    };
    let mut feeder = Some(feeder);
    let mut sink: Option<Sink> = None;
    // The first two bytes say whether the body is gzip; they can arrive in separate frames.
    let mut head: Vec<u8> = Vec::new();
    let mut received: u64 = 0;

    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| ApiError::bad_request(format!("본문을 읽다가 끊겼습니다: {e}")))?;
        let Ok(data) = frame.into_data() else { continue };
        received += data.len() as u64;
        if received > MAX_BODY_BYTES {
            return Err(too_large());
        }
        let mut chunk: &[u8] = &data;
        if sink.is_none() {
            head.extend_from_slice(chunk);
            if head.len() < 2 {
                continue;
            }
            let feeder = feeder.take().expect("the sink is chosen once");
            sink = Some(if head[0] == 0x1f && head[1] == 0x8b {
                Sink::Gzip(Box::new(MultiGzDecoder::new(feeder)))
            } else {
                Sink::Plain(Box::new(feeder))
            });
            chunk = &head;
        }
        match sink.as_mut().expect("chosen above") {
            Sink::Plain(f) => f.push(chunk).map_err(sink_error)?,
            Sink::Gzip(d) => d.write_all(chunk).map_err(sink_error)?,
        }
        if !head.is_empty() {
            head = Vec::new();
        }
    }
    let feeder = match sink {
        Some(Sink::Plain(f)) => *f,
        Some(Sink::Gzip(d)) => d.finish().map_err(sink_error)?,
        // Fewer than two bytes in all.
        None => {
            let mut f = feeder.take().expect("never moved");
            f.push(&head).map_err(sink_error)?;
            f
        }
    };
    let (sessions, stats) = feeder.finish();
    Ok((sessions, stats, received))
}

// ---------------------------------------------------------------------------------------
// Storing
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct EntryRef {
    pub id: String,
    pub local_date: Option<String>,
    pub title: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct EventCounts {
    /// Stored by this import.
    pub new: u32,
    /// Already stored under the same id (an earlier import, or live capture).
    pub duplicate: u32,
    /// Left out because live capture has the same event under another id.
    pub covered_by_live: u32,
}

/// What became of one session of the file.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct SessionReport {
    pub session_id: String,
    pub project: String,
    /// `imported` (something new was stored), `unchanged` (everything was there already),
    /// `empty` (nothing to record in the file), `project_off` or `session_paused` (not
    /// imported; send `force=1` to import anyway).
    pub state: &'static str,
    pub events: EventCounts,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    /// The session's title as the file gives it (`null` when it names none).
    pub title: Option<String>,
    /// The session's journal entries after the import, by day.
    pub entries: Vec<EntryRef>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ImportReport {
    pub sessions: Vec<SessionReport>,
    pub lines: LineStats,
    pub bytes: u64,
    pub elapsed_ms: u64,
    pub dry_run: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ImportOptions {
    pub force: bool,
    pub dry_run: bool,
    pub token_id: Option<i64>,
}

/// What live capture already stored for a session, for the "same kind, close in time" rule.
#[derive(Default)]
struct LiveEvents {
    /// Ids of every stored event of the session, imported ones included.
    ids: std::collections::HashSet<String>,
    /// Times of every stored event that is not a session end.
    times: Vec<i64>,
    prompts: Vec<(i64, String)>,
    stops: Vec<i64>,
    compacts: Vec<i64>,
    ends: Vec<i64>,
}

impl LiveEvents {
    fn near(times: &[i64], ts: i64) -> bool {
        times.iter().any(|t| (t - ts).abs() <= NEAR_MS)
    }
}

fn imported(mut payload: Value) -> Value {
    if let Value::Object(map) = &mut payload {
        map.insert("imported".to_string(), Value::Bool(true));
    }
    payload
}

fn event(id: String, ts: i64, kind: &str, payload: Value) -> SessionEvent {
    SessionEvent {
        id,
        ts: fmt_ts(ts),
        kind: kind.to_string(),
        payload: imported(payload),
    }
}

/// Turn what was read into contract events. Returns them with the number left out because
/// live capture covers them.
fn build_events(parsed: &ParsedSession, project: &str, root: &str, live: &LiveEvents) -> (Vec<SessionEvent>, u32) {
    let sid = parsed.session_id.as_str();
    let home = mapping::home_from_path_text(root).or_else(|| parsed.cwd.as_deref().and_then(mapping::home_from_path_text));
    let mut out: Vec<SessionEvent> = Vec::with_capacity(parsed.drafts.len() + 2);
    let mut covered = 0u32;
    let mut prompt_uses: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();

    // Only a file of the main conversation says when the session began and ended.
    if let Some(first) = parsed.first_ts {
        let branch = parsed.git_branch.as_deref().map(|b| REDACTOR.redact(b));
        out.push(event(
            ids::first_start(sid),
            first,
            event_kind::SESSION_START,
            json!({
                "source": "import",
                "project": project,
                // A branch name means the folder was a git repository.
                "git_root_name": branch.as_ref().map(|_| project),
                "branch": branch,
                "head_sha": null,
                "model": parsed.model,
            }),
        ));
    }

    for d in &parsed.drafts {
        match &d.kind {
            DraftKind::Prompt {
                prompt_id,
                uuid,
                text,
                from,
            } => {
                let id = match (prompt_id.as_deref(), uuid.as_deref()) {
                    (Some(pid), _) => {
                        let nth = prompt_uses.entry(pid).or_insert(0);
                        let id = ids::prompt(pid, *nth);
                        *nth += 1;
                        id
                    }
                    (None, Some(uuid)) => ids::transcript_line(sid, "prompt", uuid),
                    (None, None) => ids::bucketed(sid, "prompt", &ids::digest(&[text]), d.ts),
                };
                // Stored under another id (the hook had no prompt id to go by)?
                if !live.ids.contains(&id) && live.prompts.iter().any(|(ts, t)| t == text && (ts - d.ts).abs() <= NEAR_MS) {
                    covered += 1;
                    continue;
                }
                let payload = PromptPayload {
                    text: text.clone(),
                    from: from.clone(),
                };
                out.push(event(
                    id,
                    d.ts,
                    event_kind::PROMPT,
                    serde_json::to_value(payload).unwrap_or(Value::Null),
                ));
            }
            DraftKind::FileEdit {
                tool_use_id,
                tool,
                cwd,
                file,
                agent,
            } => {
                let path = REDACTOR.redact(&mapping::rel_path_text(root, home.as_deref(), cwd.as_deref(), file));
                out.push(event(
                    ids::tool(tool_use_id),
                    d.ts,
                    event_kind::FILE_EDIT,
                    json!({"tool": tool, "path": path, "agent": agent}),
                ));
            }
            DraftKind::Topic { tool_use_id, payload } => {
                let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
                out.push(event(ids::tool(tool_use_id), d.ts, event_kind::TOPIC, payload));
            }
            DraftKind::Bash { tool_use_id, payload } => {
                let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
                out.push(event(ids::tool(tool_use_id), d.ts, event_kind::BASH, payload));
            }
            DraftKind::BashFailed { tool_use_id, payload } => {
                let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
                out.push(event(ids::tool(tool_use_id), d.ts, event_kind::BASH_FAILED, payload));
            }
            DraftKind::Compact { uuid, trigger } => {
                if LiveEvents::near(&live.compacts, d.ts) {
                    covered += 1;
                    continue;
                }
                let id = match uuid.as_deref() {
                    Some(uuid) => ids::transcript_line(sid, "compact", uuid),
                    None => ids::bucketed(sid, "compact", "", d.ts),
                };
                let payload = match trigger {
                    Some(t) => json!({"trigger": t}),
                    None => json!({}),
                };
                out.push(event(id, d.ts, event_kind::COMPACT, payload));
            }
            DraftKind::Stop { prompt_id, message } => {
                // The same id the Stop hook gives when it reported the same message.
                let id = ids::stop(sid, prompt_id.as_deref().unwrap_or(""), message);
                if !live.ids.contains(&id) && LiveEvents::near(&live.stops, d.ts) {
                    covered += 1;
                    continue;
                }
                out.push(event(
                    id,
                    d.ts,
                    event_kind::STOP,
                    json!({"last_assistant_message": message, "git_status": [], "commits": [], "head_sha": null}),
                ));
            }
        }
    }

    if let Some(last) = parsed.last_ts {
        // The file ends here; live capture may know the session went on or how it ended.
        if live.ends.iter().any(|t| *t >= last - NEAR_MS) {
            covered += 1;
        } else {
            // What the hooks reported is stamped with its arrival, a moment after the
            // transcript's own time for it: the end goes after those events, or the fold
            // would read them as the session being resumed.
            let end = live
                .times
                .iter()
                .copied()
                .filter(|t| *t > last && *t <= last + NEAR_MS)
                .max()
                .unwrap_or(last);
            // Two milliseconds later: a write-up attached afterwards is stamped one
            // millisecond after the last event and so stays inside the session.
            out.push(event(
                ids::transcript_line(sid, "end", &last.to_string()),
                end + 2,
                event_kind::SESSION_END,
                json!({"reason": null}),
            ));
        }
    }
    (out, covered)
}

async fn entries_of(db_conn: &mut sqlx::SqliteConnection, ids: &[String]) -> Result<Vec<EntryRef>, sqlx::Error> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let row: Option<(Option<String>, String)> = sqlx::query_as("SELECT local_date, title FROM item WHERE id = ?1")
            .bind(id)
            .fetch_optional(&mut *db_conn)
            .await?;
        if let Some((local_date, title)) = row {
            out.push(EntryRef {
                id: id.clone(),
                local_date,
                title,
            });
        }
    }
    Ok(out)
}

/// Store one parsed session.
pub async fn import_session(state: &AppState, parsed: &ParsedSession, opts: ImportOptions) -> ApiResult<SessionReport> {
    let session_id = ingest::valid_session_id(&parsed.session_id)?;
    let candidate_root = parsed.cwd.as_deref().map(mapping::project_root_text);
    let candidate = candidate_root
        .as_deref()
        .and_then(mapping::base_name)
        .unwrap_or_else(|| "unknown".to_string());
    let found = capture_policy::lookup(&state.db, session_id, &candidate).await?;
    let root = found.root.clone().or(candidate_root).unwrap_or_default();

    let mut report = SessionReport {
        session_id: session_id.to_string(),
        project: found.project.clone(),
        state: "empty",
        events: EventCounts::default(),
        first_at: parsed.first_ts.map(fmt_ts),
        last_at: parsed.last_ts.map(fmt_ts),
        title: parsed.title.clone(),
        entries: Vec::new(),
    };
    if !opts.force {
        match found.decision {
            Decision::Off => {
                report.state = "project_off";
                return Ok(report);
            }
            Decision::Paused => {
                report.state = "session_paused";
                return Ok(report);
            }
            // `pending` is the policy speaking, and the policy does not apply to imports.
            Decision::Pending | Decision::Record => {}
        }
    }
    if parsed.drafts.is_empty() {
        return Ok(report);
    }

    let mut tx = state.db.begin().await?;
    let stored: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT id, ts, kind, payload FROM session_event WHERE session_id = ?1")
            .bind(session_id)
            .fetch_all(&mut *tx)
            .await?;
    let mut live = LiveEvents::default();
    let title_id = ids::session_title(session_id);
    let mut stored_title: Option<String> = None;
    for (id, ts, kind, payload) in &stored {
        if kind == event_kind::SESSION_TITLE {
            // Not something that happened at its time; handled on its own below.
            if *id == title_id {
                stored_title = serde_json::from_str::<Value>(payload)
                    .ok()
                    .and_then(|p| p.get("title").and_then(Value::as_str).map(String::from));
            }
            continue;
        }
        live.ids.insert(id.clone());
        if kind != event_kind::SESSION_END
            && let Some(ts) = parse_ts(ts)
        {
            live.times.push(ts);
        }
        let payload: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
        if payload.get("imported").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let Some(ts) = parse_ts(ts) else { continue };
        match kind.as_str() {
            event_kind::PROMPT => {
                if let Some(text) = payload.get("text").and_then(Value::as_str) {
                    live.prompts.push((ts, text.to_string()));
                }
            }
            event_kind::STOP => live.stops.push(ts),
            event_kind::COMPACT => live.compacts.push(ts),
            event_kind::SESSION_END => live.ends.push(ts),
            _ => {}
        }
    }

    let (events, covered) = build_events(parsed, &found.project, &root, &live);
    report.events.covered_by_live = covered;
    // A title the file names and the store does not have (yet, or any more).
    let new_title = parsed.title.as_deref().filter(|t| stored_title.as_deref() != Some(*t));
    let same_title = parsed.title.is_some() && new_title.is_none();

    if opts.dry_run {
        report.events.new += u32::from(new_title.is_some());
        report.events.duplicate += u32::from(same_title);
        for e in &events {
            // An id stored under another session is a duplicate too, but that takes a
            // query per event; a dry run reports this session's view.
            if live.ids.contains(&e.id) {
                report.events.duplicate += 1;
            } else {
                report.events.new += 1;
            }
        }
        report.state = if report.events.new > 0 { "imported" } else { "unchanged" };
        return Ok(report);
    }

    let (mut accepted, duplicates) = ingest::store_events(&mut tx, session_id, events).await?;
    if let Some(title) = new_title {
        let at = parsed.last_ts.or_else(|| parsed.drafts.last().map(|d| d.ts)).unwrap_or_else(now_ms);
        ingest::put_event(
            &mut tx,
            session_id,
            event(title_id, at, event_kind::SESSION_TITLE, json!({"title": title})),
        )
        .await?;
        accepted += 1;
    }
    report.events.new = accepted;
    report.events.duplicate = duplicates + u32::from(same_title);
    let dir = Some(root.as_str()).filter(|r| !r.is_empty());
    if !found.known_project {
        // Shows the project in the capture list; under `approved_only` it still waits for
        // the owner's decision as far as live capture is concerned.
        if capture_policy::policy(&state.db).await? == capture_policy::POLICY_APPROVED_ONLY {
            sqlx::query(
                "INSERT OR IGNORE INTO capture_project (name, state, dir, first_seen_at, updated_at) VALUES (?1, 'pending', ?2, ?3, ?3)",
            )
            .bind(&found.project)
            .bind(dir)
            .bind(fmt_ts(now_ms()))
            .execute(&mut *tx)
            .await?;
        } else {
            capture_policy::note_recorded(&mut tx, &found.project, dir).await?;
        }
    }
    let seen_at = parsed
        .last_ts
        .or_else(|| parsed.drafts.last().map(|d| d.ts))
        .map(fmt_ts)
        .unwrap_or_else(|| fmt_ts(now_ms()));
    capture_policy::touch_session(&mut tx, session_id, &found.project, dir, opts.token_id, &seen_at).await?;
    let entry_ids = if accepted > 0 {
        ingest::refold_session(&mut tx, &state.cfg, session_id).await?
    } else {
        ingest::session_entry_ids(&mut tx, session_id).await?
    };
    report.entries = entries_of(&mut tx, &entry_ids).await?;
    tx.commit().await?;
    report.state = if accepted > 0 { "imported" } else { "unchanged" };
    Ok(report)
}

#[derive(Deserialize, Default)]
pub struct ImportQuery {
    #[serde(default)]
    force: Option<String>,
    #[serde(default)]
    dry_run: Option<String>,
    /// For a file whose lines carry no `sessionId`.
    #[serde(default)]
    session_id: Option<String>,
    /// `text`: answer with one tab-separated line per session instead of JSON (for shell
    /// scripts without a JSON parser).
    #[serde(default)]
    format: Option<String>,
}

/// One line per session: id, state, new, duplicate, covered by live, first time, last time,
/// journal days (comma-separated), project. A last line starting with `#` carries the line
/// statistics.
fn text_report(report: &ImportReport) -> String {
    let mut out = String::new();
    for s in &report.sessions {
        let days: Vec<&str> = s.entries.iter().filter_map(|e| e.local_date.as_deref()).collect();
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            s.session_id,
            s.state,
            s.events.new,
            s.events.duplicate,
            s.events.covered_by_live,
            s.first_at.as_deref().unwrap_or("-"),
            s.last_at.as_deref().unwrap_or("-"),
            if days.is_empty() { "-".to_string() } else { days.join(",") },
            s.project.replace(['\t', '\n'], " "),
        ));
    }
    out.push_str(&format!(
        "# lines={} read={} ignored={} broken={} oversized={} bytes={} elapsed_ms={}\n",
        report.lines.total,
        report.lines.read,
        report.lines.ignored,
        report.lines.broken,
        report.lines.oversized,
        report.bytes,
        report.elapsed_ms
    ));
    out
}

fn truthy(v: &Option<String>) -> bool {
    matches!(v.as_deref().map(str::trim), Some("1" | "true" | "yes" | "on"))
}

/// `POST /api/v1/ingest/claude-code/transcript`
pub async fn import_transcript(
    State(state): State<AppState>,
    Query(q): Query<ImportQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let token_id = uploader(&state.db, &headers).await?;
    let started = Instant::now();
    let fallback = match q.session_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(ingest::valid_session_id(s)?.to_string()),
        None => None,
    };
    let (sessions, lines, bytes) = read_body(body, fallback).await?;
    let opts = ImportOptions {
        force: truthy(&q.force),
        dry_run: truthy(&q.dry_run),
        token_id,
    };
    let mut reports = Vec::with_capacity(sessions.len());
    for parsed in &sessions {
        // One unusable session id must not lose the others in the file.
        match import_session(&state, parsed, opts).await {
            Ok(r) => reports.push(r),
            Err(ApiError::Validation(_)) => continue,
            Err(e) => return Err(e),
        }
    }
    let report = ImportReport {
        sessions: reports,
        lines,
        bytes,
        elapsed_ms: started.elapsed().as_millis() as u64,
        dry_run: opts.dry_run,
    };
    if q.format.as_deref().map(str::trim) == Some("text") {
        let mut resp = Response::new(Body::from(text_report(&report)));
        resp.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        return Ok(resp);
    }
    Ok(json_response(StatusCode::OK, &report))
}
