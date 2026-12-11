//! Config file (`config.json`: server, token, options) and the per-project allow-list
//! (`projects.json`).
//!
//! Both are small JSON files. JSON instead of TOML keeps the binary free of another parser
//! and the hook path fast; the files are written by `kjko-workspace-hook login` / `enable` /
//! `narrative`, and can be edited by hand.

use crate::paths::{self, Dirs};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How the narrative layer (요약 / 한 일 / 최종 선택과 이유 / 테스트 / 남은 일) gets written.
/// The facts are recorded by the hooks in every mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrativeMode {
    /// Default: written when the owner asks for it in the session ("진행 내용 정리해서
    /// 적어줘") or runs the `wrap` skill. The Stop hook prints nothing.
    Manual,
    /// Opt-in: the Stop hook asks Claude to call `journal_note` (one extra turn).
    Auto,
    /// Opt-in: the Stop hook shows the owner a one-line reminder; nothing reaches Claude.
    Nudge,
}

impl NarrativeMode {
    /// `off` is the former name of `manual` and stays accepted.
    pub fn parse(s: &str) -> Option<NarrativeMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "manual" | "off" | "on-request" => Some(NarrativeMode::Manual),
            "auto" => Some(NarrativeMode::Auto),
            "nudge" => Some(NarrativeMode::Nudge),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            NarrativeMode::Manual => "manual",
            NarrativeMode::Auto => "auto",
            NarrativeMode::Nudge => "nudge",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct NarrativeConfig {
    /// `manual` (default), `auto` or `nudge`. An unknown value counts as `manual`.
    pub mode: String,
    /// `auto` / `nudge`: minimum minutes between two requests in one session.
    pub interval_minutes: u32,
    /// `auto` only. `context` (default): the Stop hook returns
    /// `hookSpecificOutput.additionalContext`. `block`: it returns `decision: "block"` +
    /// `reason` (older Claude Code versions).
    pub mechanism: String,
    /// The SessionStart hook tells Claude, in a few lines of context, that this project
    /// keeps a work journal and which tool writes it when the owner asks. Without it Claude
    /// only has the tool and skill descriptions to go by.
    pub session_hint: bool,
}

impl Default for NarrativeConfig {
    fn default() -> Self {
        NarrativeConfig {
            mode: "manual".into(),
            interval_minutes: 30,
            mechanism: "context".into(),
            session_hint: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Base URL of the kjko-workspace server, without a trailing slash.
    pub server: Option<String>,
    /// API token (`kjko-workspace token new`).
    pub token: Option<String>,
    pub narrative: NarrativeConfig,
    /// Extra redaction patterns (regex syntax of the `regex` crate), design 7.5.
    pub redact_patterns: Vec<String>,
    /// Owner time zone and day boundary, used only by `render` (the server has its own).
    pub tz: String,
    pub day_boundary_hour: i8,
    /// Fully sent session files older than this many days are deleted by `flush --all`.
    pub retain_days: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            server: None,
            token: None,
            narrative: NarrativeConfig::default(),
            redact_patterns: Vec::new(),
            tz: "Asia/Seoul".into(),
            day_boundary_hour: 4,
            retain_days: 30,
        }
    }
}

impl Config {
    /// Load the config; a missing file gives the defaults. A broken file also gives the
    /// defaults (a hook must never fail because of it) and the error text is returned.
    pub fn load(dirs: &Dirs) -> (Config, Option<String>) {
        match std::fs::read(dirs.config_file()) {
            Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                Ok(c) => (c, None),
                Err(e) => (Config::default(), Some(format!("config.json: {e}"))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("config.json: {e}"))),
        }
    }

    pub fn save(&self, dirs: &Dirs) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        paths::write_private_atomic(&dirs.config_file(), &bytes)
    }

    pub fn narrative_mode(&self) -> NarrativeMode {
        // Unknown text must not turn on a mode that costs an extra turn.
        NarrativeMode::parse(&self.narrative.mode).unwrap_or(NarrativeMode::Manual)
    }

    /// Server base URL and token when both are configured.
    pub fn endpoint(&self) -> Option<(&str, &str)> {
        match (self.server.as_deref(), self.token.as_deref()) {
            (Some(s), Some(t)) if !s.is_empty() && !t.is_empty() => Some((s, t)),
            _ => None,
        }
    }
}

/// Normalise a server address typed by the owner: add `http://` when no scheme is given,
/// drop a trailing slash and a trailing `/api/v1`.
pub fn normalize_server(input: &str) -> Result<String, String> {
    let mut s = input.trim().to_string();
    if s.is_empty() {
        return Err("서버 주소가 비어 있습니다".into());
    }
    if !s.contains("://") {
        s = format!("http://{s}");
    }
    if !(s.starts_with("http://") || s.starts_with("https://")) {
        return Err(format!("http:// 또는 https:// 주소여야 합니다: {s}"));
    }
    while s.ends_with('/') {
        s.pop();
    }
    if let Some(stripped) = s.strip_suffix("/api/v1") {
        s = stripped.to_string();
    }
    let host = s.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(format!("서버 주소를 읽을 수 없습니다: {input}"));
    }
    Ok(s)
}

// ---------------------------------------------------------------------------------------
// Allow-list
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ProjectEntry {
    /// Absolute path of the git root (or of the plain directory when there is no git).
    pub root: String,
    /// Project name shown in the journal: the root's folder name.
    pub name: String,
    pub enabled_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Projects {
    pub projects: Vec<ProjectEntry>,
}

impl Projects {
    pub fn load(dirs: &Dirs) -> (Projects, Option<String>) {
        match std::fs::read(dirs.projects_file()) {
            Ok(bytes) => match serde_json::from_slice::<Projects>(&bytes) {
                Ok(p) => (p, None),
                Err(e) => (Projects::default(), Some(format!("projects.json: {e}"))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Projects::default(), None),
            Err(e) => (Projects::default(), Some(format!("projects.json: {e}"))),
        }
    }

    pub fn save(&self, dirs: &Dirs) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        paths::write_private_atomic(&dirs.projects_file(), &bytes)
    }

    /// The enabled project that contains `path` (the deepest root wins). Purely lexical:
    /// no file system access.
    pub fn find(&self, path: &Path) -> Option<&ProjectEntry> {
        self.projects
            .iter()
            .filter(|p| !p.root.is_empty() && paths::is_within(Path::new(&p.root), path))
            .max_by_key(|p| p.root.len())
    }

    /// Like [`find`](Self::find), and when the lexical check fails, tries again with the
    /// canonical path (symlinked working directories).
    pub fn find_resolving(&self, path: &Path) -> Option<&ProjectEntry> {
        if self.projects.is_empty() {
            return None;
        }
        if let Some(p) = self.find(path) {
            return Some(p);
        }
        let canon = paths::canonical(path);
        if canon != path {
            self.find(&canon)
        } else {
            None
        }
    }

    /// Add a root. Returns false when it was already enabled.
    pub fn enable(&mut self, root: &Path, now: &str) -> bool {
        let root_str = root.to_string_lossy().to_string();
        if self.projects.iter().any(|p| same_path(&p.root, &root_str)) {
            return false;
        }
        self.projects.push(ProjectEntry {
            name: project_name(root),
            root: root_str,
            enabled_at: now.to_string(),
        });
        self.projects.sort_by(|a, b| a.root.cmp(&b.root));
        true
    }

    /// Remove a root. Returns false when it was not enabled.
    pub fn disable(&mut self, root: &Path) -> bool {
        let root_str = root.to_string_lossy().to_string();
        let before = self.projects.len();
        self.projects.retain(|p| !same_path(&p.root, &root_str));
        self.projects.len() != before
    }
}

fn same_path(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.replace('/', "\\")
            .eq_ignore_ascii_case(&b.replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Folder name of a root, used as the project name.
pub fn project_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "project".to_string())
}

/// The root `enable` / `disable` act on for a directory: its git root, or the directory.
pub fn project_root_for(dir: &Path) -> PathBuf {
    let dir = paths::canonical(dir);
    crate::git::find_git_root(&dir).unwrap_or(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list_matches_only_enabled_roots() {
        let mut p = Projects::default();
        assert!(p.find(Path::new("/work/shop-api/src")).is_none());
        assert!(p.enable(Path::new("/work/shop-api"), "2026-12-09T00:00:00.000Z"));
        assert!(
            !p.enable(Path::new("/work/shop-api"), "later"),
            "enabling twice is a no-op"
        );
        assert_eq!(p.projects[0].name, "shop-api");

        assert_eq!(
            p.find(Path::new("/work/shop-api")).unwrap().name,
            "shop-api"
        );
        assert_eq!(
            p.find(Path::new("/work/shop-api/src/auth")).unwrap().name,
            "shop-api"
        );
        // A sibling whose name merely starts with the same text is not inside.
        assert!(p.find(Path::new("/work/shop-api-v2")).is_none());
        assert!(p.find(Path::new("/work")).is_none());
        assert!(p.find(Path::new("/elsewhere")).is_none());

        assert!(p.disable(Path::new("/work/shop-api")));
        assert!(!p.disable(Path::new("/work/shop-api")));
        assert!(p.find(Path::new("/work/shop-api/src")).is_none());
    }

    #[test]
    fn deepest_enabled_root_wins() {
        let mut p = Projects::default();
        p.enable(Path::new("/work/mono"), "t");
        p.enable(Path::new("/work/mono/packages/web"), "t");
        assert_eq!(
            p.find(Path::new("/work/mono/packages/web/src"))
                .unwrap()
                .name,
            "web"
        );
        assert_eq!(
            p.find(Path::new("/work/mono/packages/api")).unwrap().name,
            "mono"
        );
    }

    #[test]
    fn config_defaults_and_tolerance() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(
            c.narrative_mode(),
            NarrativeMode::Manual,
            "the narrative is written on request unless the owner opts in"
        );
        assert!(c.narrative.session_hint);
        assert_eq!(c.narrative.interval_minutes, 30);
        assert_eq!(c.tz, "Asia/Seoul");
        assert!(c.endpoint().is_none());
        // Unknown keys are ignored, an unknown mode falls back to manual.
        let c: Config = serde_json::from_str(
            r#"{"server":"http://h:1","token":"t","narrative":{"mode":"weird"},"future":1}"#,
        )
        .unwrap();
        assert_eq!(c.endpoint(), Some(("http://h:1", "t")));
        assert_eq!(c.narrative_mode(), NarrativeMode::Manual);
        let c: Config = serde_json::from_str(r#"{"narrative":{"mode":"nudge"}}"#).unwrap();
        assert_eq!(c.narrative_mode(), NarrativeMode::Nudge);
        let c: Config = serde_json::from_str(r#"{"narrative":{"mode":"Auto"}}"#).unwrap();
        assert_eq!(c.narrative_mode(), NarrativeMode::Auto);
        // The former name of the default mode is still read, and saved under the new name.
        let c: Config =
            serde_json::from_str(r#"{"narrative":{"mode":"off","session_hint":false}}"#).unwrap();
        assert_eq!(c.narrative_mode(), NarrativeMode::Manual);
        assert!(!c.narrative.session_hint);
        assert_eq!(NarrativeMode::parse("off").unwrap().as_str(), "manual");
    }

    #[test]
    fn server_address_is_normalised() {
        assert_eq!(
            normalize_server("10.0.0.5:8787").unwrap(),
            "http://10.0.0.5:8787"
        );
        assert_eq!(
            normalize_server("http://home.example:8787/").unwrap(),
            "http://home.example:8787"
        );
        assert_eq!(
            normalize_server("https://workspace.example/api/v1/").unwrap(),
            "https://workspace.example"
        );
        assert!(normalize_server("").is_err());
        assert!(normalize_server("ftp://x").is_err());
    }
}
