//! Wire types of `docs/api-v1.md`.
//!
//! Everything deserialises leniently (`#[serde(default)]`): the hook contract changes with
//! Claude Code versions, so a missing field must never make a whole batch unreadable.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Item kind. Stored and sent as a lowercase string.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Page,
    Task,
    Block,
    Entry,
    Day,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Page, Kind::Task, Kind::Block, Kind::Entry, Kind::Day];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Page => "page",
            Kind::Task => "task",
            Kind::Block => "block",
            Kind::Entry => "entry",
            Kind::Day => "day",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Where an item came from.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Manual,
    ClaudeCode,
    ClaudeChat,
    Import,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::Manual, Source::ClaudeCode, Source::ClaudeChat, Source::Import];

    pub fn as_str(self) -> &'static str {
        match self {
            Source::Manual => "manual",
            Source::ClaudeCode => "claude_code",
            Source::ClaudeChat => "claude_chat",
            Source::Import => "import",
        }
    }

    pub fn parse(s: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Link relation.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Rel {
    DependsOn,
    Logs,
    Mentions,
    Continues,
}

impl Rel {
    pub const ALL: [Rel; 4] = [Rel::DependsOn, Rel::Logs, Rel::Mentions, Rel::Continues];

    pub fn as_str(self) -> &'static str {
        match self {
            Rel::DependsOn => "depends_on",
            Rel::Logs => "logs",
            Rel::Mentions => "mentions",
            Rel::Continues => "continues",
        }
    }

    pub fn parse(s: &str) -> Option<Rel> {
        Rel::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Valid `status` values of a task.
/// Board order: 기획, 대기, 진행 중, 운영, 완료, 취소.
pub const TASK_STATUSES: [&str; 6] = ["planning", "todo", "doing", "ops", "done", "cancelled"];
/// Valid `status` values of a journal entry.
pub const ENTRY_STATUSES: [&str; 3] = ["live", "final", "trivial"];
/// Fields of an auto entry that become locked when the owner edits them.
pub const LOCKABLE_FIELDS: [&str; 8] = ["title", "body_md", "start_at", "end_at", "project", "tags", "status", "local_date"];

/// The one record type behind pages, tasks, time blocks, journal entries and day notes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body_md: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub start_at: Option<String>,
    #[serde(default)]
    pub end_at: Option<String>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub local_date: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub progress: Option<i64>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "empty_object")]
    pub props: Value,
    #[serde(default)]
    pub facts: Option<Facts>,
    #[serde(default)]
    pub pending_md: Option<String>,
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub locked_fields: Vec<String>,
    #[serde(default)]
    pub sort_key: Option<f64>,
    /// Progress state on the status board; for a task it equals `status`.
    #[serde(default)]
    pub work_state: Option<String>,
    #[serde(default)]
    pub work_state_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

/// Machine-owned facts of one session entry.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Facts {
    pub session_id: String,
    pub project: Option<String>,
    pub git: GitFacts,
    /// `[start, end]` pairs in UTC; a gap of 5+ minutes starts a new span.
    pub active_spans: Vec<(String, String)>,
    pub active_minutes: i64,
    pub prompts: Vec<PromptFact>,
    pub files: Vec<FileFact>,
    pub commands: Vec<CommandFact>,
    pub tests: Vec<TestFact>,
    pub end_reason: Option<String>,
    pub has_narrative: bool,
    /// Where the facts of this entry came from: `live` (hooks while the session ran),
    /// `import` (a transcript imported afterwards) or `mixed`. Facts stored before this
    /// field existed lack it; read a missing value as `live`.
    #[serde(default = "origin_live")]
    pub origin: String,
}

fn origin_live() -> String {
    "live".to_string()
}

impl Default for Facts {
    fn default() -> Self {
        Facts {
            session_id: String::new(),
            project: None,
            git: GitFacts::default(),
            active_spans: Vec::new(),
            active_minutes: 0,
            prompts: Vec::new(),
            files: Vec::new(),
            commands: Vec::new(),
            tests: Vec::new(),
            end_reason: None,
            has_narrative: false,
            origin: origin_live(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct GitFacts {
    pub root_name: Option<String>,
    pub branch: Option<String>,
    pub start_sha: Option<String>,
    pub end_sha: Option<String>,
    pub commits: Vec<Commit>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct PromptFact {
    pub ts: String,
    pub text: String,
    /// Set when no person typed the prompt in this session: another session (or Claude Code
    /// itself) delivered it. `text` is then what the message says, without its wrapping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<PromptFrom>,
}

impl PromptFact {
    /// Whether the prompt may title a journal entry: typed by a person, or a task or message
    /// another session gave this one. Reports and notifications never do.
    pub fn may_title(&self) -> bool {
        self.from.as_ref().is_none_or(|f| f.asks())
    }
}

/// Who delivered a prompt that no person typed in the session. See
/// [`crate::delivered_message`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct PromptFrom {
    /// One of [`crate::delivered_message::kind`]: `handoff`, `message`, `report`,
    /// `waiting`, `task`.
    pub kind: String,
    /// The other session's name, when the message gives one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl PromptFrom {
    /// A task or a message: something this session was asked, not a report back to it.
    pub fn asks(&self) -> bool {
        matches!(
            self.kind.as_str(),
            crate::delivered_message::kind::HANDOFF | crate::delivered_message::kind::MESSAGE
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct FileFact {
    pub path: String,
    pub edits: i64,
    /// `tool` (seen in an edit hook) or `git` (only seen in `git status`).
    pub via: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct CommandFact {
    pub ts: String,
    pub cmd: String,
    pub desc: Option<String>,
    /// `ok` or `failed`.
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TestFact {
    pub ts: String,
    pub cmd: String,
    /// `passed`, `failed` or `unknown`.
    pub status: String,
    pub summary: Option<String>,
}

/// A directed link between two items.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub src: String,
    pub dst: String,
    pub rel: Rel,
}

// ---------------------------------------------------------------------------------------
// Ingest (hook client -> server)
// ---------------------------------------------------------------------------------------

/// Known event kinds. Unknown kinds are stored but ignored by the fold.
pub mod event_kind {
    pub const SESSION_START: &str = "session_start";
    pub const PROMPT: &str = "prompt";
    pub const FILE_EDIT: &str = "file_edit";
    pub const BASH: &str = "bash";
    pub const BASH_FAILED: &str = "bash_failed";
    pub const COMPACT: &str = "compact";
    pub const STOP: &str = "stop";
    pub const SESSION_END: &str = "session_end";
    pub const NARRATIVE: &str = "narrative";
    /// The name of the session (`{title}`). Not activity: it only titles the entries.
    pub const SESSION_TITLE: &str = "session_title";
    /// What Claude said the work is about, in a line it wrote for the person ([`super::TopicPayload`]).
    pub const TOPIC: &str = "topic";
}

/// A string field that must never make a whole batch unreadable: anything that is not a
/// string (null, a number, an object) reads as the empty string.
fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        _ => String::new(),
    })
}

/// The event list of a batch: elements that are not objects are dropped, and a value that
/// is not an array reads as no events.
fn lenient_events<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SessionEvent>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => items
            .into_iter()
            .filter(Value::is_object)
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => Vec::new(),
    })
}

/// One raw event of a Claude Code session, as sent by the hook client and stored by the server.
///
/// `id`, `ts` and `kind` read as empty strings when they are missing or not strings; the
/// server skips an event without id or kind and stamps an unreadable `ts` with its own clock.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SessionEvent {
    /// ULID generated by the client; the server ignores duplicates.
    #[serde(deserialize_with = "lenient_string")]
    pub id: String,
    /// Client clock, RFC 3339 UTC.
    #[serde(deserialize_with = "lenient_string")]
    pub ts: String,
    #[serde(deserialize_with = "lenient_string")]
    pub kind: String,
    pub payload: Value,
}

impl SessionEvent {
    /// Build an event with a fresh ULID and the given timestamp (epoch milliseconds).
    pub fn new(kind: &str, ts_ms: i64, payload: impl Serialize) -> SessionEvent {
        SessionEvent {
            id: crate::new_id(),
            ts: crate::time::fmt_ts(ts_ms),
            kind: kind.to_string(),
            payload: serde_json::to_value(payload).unwrap_or(Value::Null),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct IngestRequest {
    #[serde(deserialize_with = "lenient_string")]
    pub client_version: String,
    #[serde(deserialize_with = "lenient_events")]
    pub events: Vec<SessionEvent>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct IngestResponse {
    pub accepted: u32,
    pub duplicates: u32,
    pub entry_ids: Vec<String>,
}

// Typed payloads. The hook client builds these; the fold reads payloads field by field so
// that a wrong type in one field never loses the rest.

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SessionStartPayload {
    pub source: String,
    pub project: String,
    pub git_root_name: Option<String>,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub model: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct PromptPayload {
    pub text: String,
    /// Set for a prompt another session (or Claude Code itself) delivered; `text` is then
    /// what it says, without its wrapping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<PromptFrom>,
}

/// A line Claude wrote about the work for the person, from a tool of the Claude desktop app:
/// the summary that closes a turn (`recap`), the sentence that opens a task's plan (`plan`,
/// with the plan's `scope`), or the name of a new chapter of the session (`chapter`). The
/// journal titles a day with them instead of the chat text that asked for the work.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TopicPayload {
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct FileEditPayload {
    pub tool: String,
    /// Path relative to the git root.
    pub path: String,
    /// True when a sub-agent made the edit.
    pub agent: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TestResult {
    /// `passed`, `failed` or `unknown`.
    pub status: String,
    pub summary: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct BashPayload {
    pub command: String,
    pub description: Option<String>,
    pub test: Option<TestResult>,
    /// Branch git named in the output of a committing command. Only the raw hook route
    /// sets it (the native client reads the branch from `.git`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Commits the command reported in its output (`[branch sha] subject` lines). Only
    /// the raw hook route sets it (the native client sends commits with `stop`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<Commit>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct BashFailedPayload {
    pub command: String,
    pub exit_code: Option<i64>,
    pub error_first_line: Option<String>,
    pub is_test: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct GitStatusEntry {
    pub path: String,
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct StopPayload {
    pub last_assistant_message: Option<String>,
    pub git_status: Vec<GitStatusEntry>,
    pub commits: Vec<Commit>,
    pub head_sha: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SessionEndPayload {
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Decision {
    pub choice: String,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NarrativePayload {
    pub summary: String,
    pub done: Vec<String>,
    pub decisions: Vec<Decision>,
    pub tests_note: Option<String>,
    pub remaining: Vec<String>,
    pub tags: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn item_round_trips_and_defaults() {
        let v = json!({"id": "01J", "kind": "entry"});
        let item: Item = serde_json::from_value(v).unwrap();
        assert_eq!(item.kind, Kind::Entry);
        assert_eq!(item.source, Source::Manual);
        assert!(item.tags.is_empty());
        assert_eq!(item.props, json!({}));
        let back = serde_json::to_value(&item).unwrap();
        assert_eq!(back["kind"], "entry");
        assert_eq!(back["source"], "manual");
        assert_eq!(back["parent_id"], Value::Null);
        let again: Item = serde_json::from_value(back).unwrap();
        assert_eq!(again, item);
    }

    #[test]
    fn facts_spans_are_pairs_on_the_wire() {
        let facts = Facts {
            session_id: "s1".into(),
            active_spans: vec![("2026-12-09T01:00:00.000Z".into(), "2026-12-09T01:10:00.000Z".into())],
            ..Default::default()
        };
        let v = serde_json::to_value(&facts).unwrap();
        assert_eq!(v["active_spans"], json!([["2026-12-09T01:00:00.000Z", "2026-12-09T01:10:00.000Z"]]));
        assert_eq!(v["git"]["commits"], json!([]));
        // Missing fields are tolerated.
        let f: Facts = serde_json::from_value(json!({"session_id": "x"})).unwrap();
        assert_eq!(f.session_id, "x");
        assert!(!f.has_narrative);
    }

    #[test]
    fn enums_use_contract_strings() {
        assert_eq!(serde_json::to_string(&Rel::DependsOn).unwrap(), "\"depends_on\"");
        assert_eq!(serde_json::to_string(&Source::ClaudeCode).unwrap(), "\"claude_code\"");
        assert_eq!(Kind::parse("block"), Some(Kind::Block));
        assert_eq!(Kind::parse("nope"), None);
        assert_eq!(Rel::parse("logs"), Some(Rel::Logs));
        assert_eq!(Source::parse("import"), Some(Source::Import));
    }

    #[test]
    fn ingest_request_tolerates_missing_fields() {
        let req: IngestRequest = serde_json::from_value(json!({"events": [{"id": "a", "kind": "future_kind"}, {}]})).unwrap();
        assert_eq!(req.events.len(), 2);
        assert_eq!(req.events[0].kind, "future_kind");
        assert_eq!(req.events[1].payload, Value::Null);
    }

    #[test]
    fn one_malformed_event_does_not_make_the_batch_unreadable() {
        let req: IngestRequest = serde_json::from_value(json!({
            "client_version": 7,
            "events": [
                {"id": "a", "ts": "2026-12-09T01:00:00Z", "kind": "prompt", "payload": {"text": "x"}},
                {"id": "b", "ts": null, "kind": "prompt"},
                {"id": 5, "ts": 1797000000, "kind": "prompt"},
                {"id": "d", "ts": "2026-12-09T01:00:01Z", "kind": null},
                null,
                "not an event",
                [1, 2],
                {"id": "e", "ts": "2026-12-09T01:00:02Z", "kind": "stop", "payload": "text payload"}
            ]
        }))
        .expect("a batch with broken events still parses");
        assert_eq!(req.client_version, "");
        let seen: Vec<(&str, &str, &str)> = req.events.iter().map(|e| (e.id.as_str(), e.ts.as_str(), e.kind.as_str())).collect();
        assert_eq!(
            seen,
            vec![
                ("a", "2026-12-09T01:00:00Z", "prompt"),
                ("b", "", "prompt"),
                ("", "", "prompt"),
                ("d", "2026-12-09T01:00:01Z", ""),
                ("e", "2026-12-09T01:00:02Z", "stop"),
            ]
        );
        // `events` of the wrong type is an empty batch, not an error.
        let req: IngestRequest = serde_json::from_value(json!({"events": "oops"})).unwrap();
        assert!(req.events.is_empty());
        // One event on its own (as the hook reads its outbox lines) is as tolerant.
        let ev: SessionEvent = serde_json::from_str(r#"{"id":"x","ts":null,"kind":3}"#).unwrap();
        assert_eq!((ev.id.as_str(), ev.ts.as_str(), ev.kind.as_str()), ("x", "", ""));
    }

    #[test]
    fn typed_payloads_serialise_like_the_contract() {
        let p = BashPayload {
            command: "cargo test".into(),
            description: None,
            test: Some(TestResult {
                status: "passed".into(),
                summary: Some("12 passed".into()),
            }),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"command": "cargo test", "description": null, "test": {"status": "passed", "summary": "12 passed"}})
        );
        let ev = SessionEvent::new(
            event_kind::PROMPT,
            0,
            PromptPayload {
                text: "안녕".into(),
                from: None,
            },
        );
        assert_eq!(ev.id.len(), 26);
        assert_eq!(ev.ts, "1970-01-01T00:00:00.000Z");
        assert_eq!(ev.payload, json!({"text": "안녕"}));
    }
}
