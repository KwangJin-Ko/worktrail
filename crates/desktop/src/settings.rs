//! Where the app keeps its things on this PC, and which server it opens.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Server opened when nothing was chosen yet: set at build time with `KJKO_APP_SERVER`, for a
/// build handed out by one server. Without it the app asks for the address at its first start.
pub const DEFAULT_SERVER: Option<&str> = option_env!("KJKO_APP_SERVER");

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub server: Option<String>,
}

fn env_dir(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("kjko-workspace")
}
/// Settings: `%APPDATA%\kjko-workspace`.
pub fn config_dir() -> PathBuf {
    env_dir("APPDATA")
}
/// Browser data (the login), the log and downloads in progress: `%LOCALAPPDATA%\kjko-workspace`.
pub fn local_dir() -> PathBuf {
    env_dir("LOCALAPPDATA")
}

/// `http://host:port` without a trailing slash; `None` when it is not an http(s) address.
pub fn clean_server(input: &str) -> Option<String> {
    let s = input.trim().trim_end_matches('/');
    let s = if s.contains("://") { s.to_string() } else { format!("http://{s}") };
    let rest = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || rest.contains(char::is_whitespace) || rest.contains('/') {
        return None;
    }
    Some(s)
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(config_dir().join("app.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(config_dir())?;
        std::fs::write(config_dir().join("app.json"), serde_json::to_vec_pretty(self).unwrap_or_default())
    }
    /// The chosen server, else the one the build names, else none yet.
    pub fn server(&self) -> Option<String> {
        self.server.as_deref().and_then(clean_server).or_else(|| DEFAULT_SERVER.and_then(clean_server))
    }
}

/// One line into `%LOCALAPPDATA%\kjko-workspace\app.log` (there is no console to print to).
pub fn log(line: &str) {
    use std::io::Write;
    let dir = local_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("app.log");
    // Start over once it is large; the last lines are what matters.
    if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{secs} {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses() {
        assert_eq!(clean_server(" 192.0.2.10:8787/ ").as_deref(), Some("http://192.0.2.10:8787"));
        assert_eq!(clean_server("https://work.example").as_deref(), Some("https://work.example"));
        assert_eq!(clean_server("http://a:1/path"), None);
        assert_eq!(clean_server("ftp://a"), None);
        assert_eq!(clean_server(""), None);
    }
}
