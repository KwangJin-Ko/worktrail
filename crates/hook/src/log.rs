//! Error log for the hook path. Hooks never print errors (stdout would reach Claude and
//! stderr would clutter the terminal); they append to `<state>/hook.log` instead.

use crate::paths::Dirs;
use std::io::Write;

/// The log file is rotated to `hook.log.1` once it grows past this size.
const MAX_LOG_BYTES: u64 = 512 * 1024;

/// Append one line. Never fails and never panics.
pub fn log(dirs: &Dirs, context: &str, message: &str) {
    let path = dirs.log_file();
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > MAX_LOG_BYTES
    {
        let mut old = path.clone().into_os_string();
        old.push(".1");
        let _ = std::fs::rename(&path, old);
    }
    let line = format!(
        "{} [{}] {}\n",
        workspace_core::time::fmt_ts(workspace_core::time::now_ms()),
        context,
        message.replace('\n', " ")
    );
    let open = || {
        crate::paths::private_open_options()
            .append(true)
            .create(true)
            .open(&path)
    };
    let file = open().or_else(|_| {
        let _ = crate::paths::create_private_dir(&dirs.state);
        open()
    });
    if let Ok(mut f) = file {
        let _ = f.write_all(line.as_bytes());
    }
}
