//! Start a process that outlives the hook (the flush).
//!
//! The hook must return at once, and Claude Code waits for a hook's output pipes to close
//! (hooks reference, "Hooks that start a background process"), so the child gets no
//! inherited stdio and leaves the hook's process group / session.
//!
//! - Unix: `setsid()` in the child, so a signal sent to the hook's process group or a
//!   closing terminal does not reach it.
//! - Windows: `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`, and `CREATE_BREAKAWAY_FROM_JOB`
//!   when the job allows it (Claude Code may run hooks inside a job object that is closed
//!   with the hook). Written against the documented Win32 flags; not yet run on Windows.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};

fn base_command(exe: &Path, args: &[&OsStr]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

#[cfg(unix)]
pub fn spawn_detached(exe: &Path, args: &[&OsStr]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = base_command(exe, args);
    // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent; it is the
    // only thing done between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            // Failure (already a group leader) is harmless: the child still runs.
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_child| ())
}

#[cfg(windows)]
pub fn spawn_detached(exe: &Path, args: &[&OsStr]) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Breaking away fails with ERROR_ACCESS_DENIED when the job forbids it; then stay in.
    match base_command(exe, args)
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(_) => base_command(exe, args)
            .creation_flags(flags)
            .spawn()
            .map(|_child| ()),
    }
}

#[cfg(not(any(unix, windows)))]
pub fn spawn_detached(exe: &Path, args: &[&OsStr]) -> std::io::Result<()> {
    base_command(exe, args).spawn().map(|_child| ())
}
