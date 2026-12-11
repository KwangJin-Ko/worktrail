//! Config and state locations (design 7.4).
//!
//! | OS      | config                              | state                                    |
//! |---------|-------------------------------------|------------------------------------------|
//! | Linux   | `$XDG_CONFIG_HOME/worktrail` or `~/.config/worktrail` | `$XDG_STATE_HOME/worktrail` or `~/.local/state/worktrail` |
//! | macOS   | `~/Library/Application Support/worktrail` | `~/Library/Application Support/worktrail/state` |
//! | Windows | `%APPDATA%\worktrail`                    | `%LOCALAPPDATA%\worktrail`                    |
//!
//! `WORKTRAIL_CONFIG_DIR` and `WORKTRAIL_STATE_DIR` override both (used by every test).
//! The plugin data folder is deliberately not used: Claude Code deletes it on uninstall.
//!
//! When the home folder is not known (`HOME` unset, as under some service managers) and no
//! override is given, there is NO location: nothing falls back to the current directory,
//! which for a hook is the project tree, where recorded prompts could end up in a commit.

use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Dirs {
    pub config: PathBuf,
    pub state: PathBuf,
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Like [`env_path`], for variables that must hold an absolute path (the XDG base
/// directory specification says a relative value is to be ignored).
#[cfg(all(not(windows), not(target_os = "macos")))]
fn env_abs_path(name: &str) -> Option<PathBuf> {
    env_path(name).filter(|p| p.is_absolute())
}

/// The user's home folder, from the environment only (no passwd lookup: it must be fast).
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env_path("USERPROFILE").or_else(|| env_path("HOME"))
    }
    #[cfg(not(windows))]
    {
        env_path("HOME")
    }
}

#[cfg(windows)]
fn default_dirs() -> Option<(PathBuf, PathBuf)> {
    let home = home_dir();
    let roaming =
        env_path("APPDATA").or_else(|| Some(home.as_ref()?.join("AppData").join("Roaming")))?;
    let local =
        env_path("LOCALAPPDATA").or_else(|| Some(home.as_ref()?.join("AppData").join("Local")))?;
    Some((roaming.join("worktrail"), local.join("worktrail")))
}

#[cfg(target_os = "macos")]
fn default_dirs() -> Option<(PathBuf, PathBuf)> {
    let base = home_dir()?
        .join("Library")
        .join("Application Support")
        .join("worktrail");
    Some((base.clone(), base.join("state")))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn default_dirs() -> Option<(PathBuf, PathBuf)> {
    let home = home_dir().filter(|h| h.is_absolute());
    let config =
        env_abs_path("XDG_CONFIG_HOME").or_else(|| Some(home.as_ref()?.join(".config")))?;
    let state = env_abs_path("XDG_STATE_HOME")
        .or_else(|| Some(home.as_ref()?.join(".local").join("state")))?;
    Some((config.join("worktrail"), state.join("worktrail")))
}

/// The folder used before the rename, when it exists and the new one does not: a PC set up
/// then keeps its login and its unsent records.
fn or_earlier(dir: PathBuf) -> PathBuf {
    if dir.exists() {
        return dir;
    }
    match dir.to_str().map(|s| PathBuf::from(s.replace("worktrail", "kjko-workspace"))) {
        Some(old) if old != dir && old.exists() => old,
        _ => dir,
    }
}

impl Dirs {
    /// Resolve from the environment: overrides first, then the platform defaults.
    /// `None` when a location is needed that the environment does not give (no home
    /// folder): the caller must stop instead of writing somewhere else.
    pub fn from_env() -> Option<Dirs> {
        let (config, state) = match (env_path("WORKTRAIL_CONFIG_DIR"), env_path("WORKTRAIL_STATE_DIR")) {
            (Some(c), Some(s)) => (c, s),
            (c, s) => {
                let (dc, ds) = default_dirs()?;
                (c.unwrap_or_else(|| or_earlier(dc)), s.unwrap_or_else(|| or_earlier(ds)))
            }
        };
        Some(Dirs { config, state })
    }

    /// Explicit locations (tests).
    pub fn at(config: impl Into<PathBuf>, state: impl Into<PathBuf>) -> Dirs {
        Dirs {
            config: config.into(),
            state: state.into(),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.json")
    }
    pub fn projects_file(&self) -> PathBuf {
        self.config.join("projects.json")
    }
    pub fn outbox_dir(&self) -> PathBuf {
        self.state.join("outbox")
    }
    pub fn paused_dir(&self) -> PathBuf {
        self.state.join("paused")
    }
    pub fn log_file(&self) -> PathBuf {
        self.state.join("hook.log")
    }
    pub fn flush_status_file(&self) -> PathBuf {
        self.state.join("flush-status.json")
    }
}

/// Create a directory (and parents) that only the owner can enter on Unix.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        // %APPDATA% and %LOCALAPPDATA% are already private to the user by their ACL.
        std::fs::create_dir_all(dir)
    }
}

/// Write a file atomically (temp file + rename) with owner-only permissions on Unix.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all().ok();
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Strip the `\\?\` prefix `canonicalize` adds on Windows, so stored roots look normal.
pub fn simplify(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return PathBuf::from(rest.to_string());
            }
        }
        path
    }
    #[cfg(not(windows))]
    {
        path
    }
}

/// Canonical form of a path for comparisons; falls back to the path itself.
pub fn canonical(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => simplify(p),
        Err(_) => path.to_path_buf(),
    }
}

/// True when `path` is `root` or lies below it (component-wise; case-insensitive on Windows).
pub fn is_within(root: &Path, path: &Path) -> bool {
    #[cfg(windows)]
    {
        let r = root.to_string_lossy().replace('/', "\\").to_lowercase();
        let p = path.to_string_lossy().replace('/', "\\").to_lowercase();
        Path::new(&p).starts_with(Path::new(&r))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

/// Replace the home folder prefix with `~` and use forward slashes.
pub fn tilde(path: &Path) -> String {
    if let Some(home) = home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        let rest = rest.to_string_lossy().replace('\\', "/");
        return if rest.is_empty() {
            "~".to_string()
        } else {
            format!("~/{rest}")
        };
    }
    path.to_string_lossy().replace('\\', "/")
}

/// `OpenOptions` for files that hold session content (outbox, log, queued notes): on Unix
/// they are created readable by the owner only, like the folders they live in.
pub fn private_open_options() -> std::fs::OpenOptions {
    #[allow(unused_mut)]
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn within_is_component_wise() {
        assert!(is_within(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_within(Path::new("/a/b"), Path::new("/a/b/c/d.rs")));
        assert!(!is_within(Path::new("/a/b"), Path::new("/a/bc")));
        assert!(!is_within(Path::new("/a/b"), Path::new("/a")));
    }

    #[test]
    fn explicit_dirs_give_expected_files() {
        let d = Dirs::at("/x/cfg", "/x/state");
        assert_eq!(d.config_file(), Path::new("/x/cfg/config.json"));
        assert_eq!(d.projects_file(), Path::new("/x/cfg/projects.json"));
        assert_eq!(d.outbox_dir(), Path::new("/x/state/outbox"));
    }
}
