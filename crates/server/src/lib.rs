//! worktrail server: HTTP API (`docs/api-v1.md`), SQLite storage and CLI commands.

pub mod app_updates;
pub mod auth;
pub mod backup;
pub mod board;
pub mod capture_policy;
pub mod config;
pub mod db;
pub mod demo_data;
pub mod error;
pub mod hook_ingest;
pub mod ingest;
pub mod items;
pub mod journal_timeline_gantt;
pub mod links_tags;
pub mod mcp_http;
pub mod codes;
pub mod files;
pub mod projects;
pub mod reindex;
pub mod router;
pub mod search;
pub mod session_narrative;
pub mod static_files;
pub mod today;
pub mod transcript_import;
pub mod transcript_parse;
pub mod workspace_tools;

pub use config::Config;
pub use router::{AppState, build_app};
