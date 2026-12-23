//! Shared model and logic for worktrail.
//!
//! This crate is deliberately dependency-light (no async runtime, no database, no HTTP)
//! because the tiny `worktrail-hook` binary links it and must start in milliseconds.
//!
//! Modules:
//! - [`model`]: wire types of `docs/api-v1.md` (Item, Facts, Link, ingest events).
//! - [`time`]: timestamp parsing/formatting and the journal `local_date` rule.
//! - [`text`]: NFC normalisation and character-safe truncation.
//! - [`prompt_topic`]: which stored prompts say what a session was about (entry titles).
//! - [`delivered_message`]: prompts another session or Claude Code delivered (a handed-over
//!   task, a message, a report, a task notification): who sent them and what they say.
//! - [`checklist`]: the check boxes of a Markdown text (the "오늘" screen).
//! - [`redact`]: best-effort secret redaction (design section 7.5).
//! - [`session_fold`]: deterministic fold of one session's events into per-day journal entries.
//! - [`search_query`]: search query parser (contract "Query rules") and snippet builder.
//! - [`hook_event_mapping`]: Claude Code hook input -> contract events (used by the native
//!   client on the laptop and by the server's raw hook ingest).
//! - [`test_commands`]: test-command detection and result summary lines.
//! - [`journal_tool`]: the `journal_note` tool (schema, argument cleaning) and the session
//!   hint, shared by the stdio MCP server of the native client and the server's `/mcp`.

pub mod app_release;
pub mod checklist;
pub mod delivered_message;
pub mod hook_event_mapping;
pub mod journal_tool;
pub mod model;
pub mod prompt_topic;
pub mod redact;
pub mod search_query;
pub mod session_fold;
pub mod test_commands;
pub mod text;
pub mod time;

pub use model::*;
pub use redact::{redact, redact_command, redact_value};
pub use session_fold::{FoldConfig, FoldedEntry, fold_session};

/// Generate a new ULID string (26 chars, Crockford base32, time-ordered).
pub fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}
