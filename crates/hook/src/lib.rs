//! `kjko-workspace-hook`: the Claude Code capture client of kjko's workspace.
//!
//! One small binary plays four roles:
//! - `kjko-workspace-hook hook <Event>`: called by Claude Code hooks. Reads the hook JSON from stdin,
//!   maps it to a contract event (`docs/api-v1.md`, "Ingest"), redacts, appends one line to
//!   the per-session outbox and exits. No network on this path.
//! - `kjko-workspace-hook flush`: sends unsent outbox lines to the server (started detached by the
//!   SessionStart / Stop / SessionEnd hooks).
//! - `kjko-workspace-hook mcp`: a stdio MCP server exposing `journal_note`, which only appends a
//!   `narrative` event to the outbox.
//! - Terminal commands: `enable`, `disable`, `status`, `login`, `render`, `pause`, ...
//!
//! Design goals: start in a few milliseconds (no async runtime, lazy regexes, plain files),
//! never block or break Claude Code (always exit 0 from a hook, errors go to a log file),
//! and tolerate changes in the hook input (every input field is optional).

pub mod cli;
pub mod config;
pub mod detached_process;
pub mod event_mapping;
pub mod flush;
pub mod git;
pub mod hook_handler;
pub mod http;
pub mod log;
pub mod manual_note;
pub mod mcp;
pub mod narrative;
pub mod outbox;
pub mod paths;
pub mod render_today;

/// Version string sent to the server as `client_version`.
pub const CLIENT_VERSION: &str = concat!("kjko-workspace-hook/", env!("CARGO_PKG_VERSION"));

pub use workspace_core::journal_tool::{
    MCP_SERVER_NAME, MCP_TOOL_NAME, PLUGIN_NAME, full_tool_name,
};
/// Test-command detection lives in the shared crate (the server's raw hook ingest uses it too).
pub use workspace_core::test_commands;
