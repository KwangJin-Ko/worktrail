//! Local outbox: one append-only JSON-lines file per session.
//!
//! ```text
//! <state>/outbox/<name>.jsonl      one contract event per line, exactly as sent to the server
//! <state>/outbox/<name>.cursor     byte offset up to which the server confirmed receipt
//! <state>/outbox/<name>.meta.json  project root, start commit, baseline of dirty files
//! <state>/outbox/<name>.narr.json  when the Stop hook last asked for a narrative
//! <state>/outbox/<name>.lock       lock file held while a flush works on the session
//! ```
//!
//! `<name>` is the session id with every byte outside `[A-Za-z0-9_-]` written as `%XX`.
//!
//! Appends are one `write` call on a file opened in append mode, so concurrent hooks (several
//! tools finishing at once, sub-agents) never interleave inside a line. Readers ignore a
//! trailing partial line. A partial line can be left behind by a crash or a full disk in
//! the middle of a write; the next append starts on a new line, so only the torn event is
//! lost and not the one after it. Files are read as bytes, line by line: a tear inside a
//! multi-byte character spoils that line only.

use crate::paths::{self, Dirs};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use workspace_core::SessionEvent;

/// Longest file-name stem we accept (the server limits session ids to 200 characters).
const MAX_NAME_LEN: usize = 200;

/// Facts about a session that are fixed when the first event is recorded.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SessionMeta {
    pub session_id: String,
    /// Project root (the enabled root).
    pub root: String,
    pub project: String,
    pub started_at: String,
    /// HEAD at the first event; new commits are listed relative to it.
    pub start_sha: Option<String>,
    /// Paths that were already modified or untracked when the session started; they are
    /// left out of later `git status` reports. `None` when git could not be asked.
    pub baseline_dirty: Option<Vec<String>>,
}

/// Throttle state of the narrative request (design 7.3).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct NarrativeState {
    pub last_request_ms: Option<i64>,
    pub requests: u32,
}

/// One session file in the outbox.
#[derive(Clone, Debug)]
pub struct SessionFile {
    pub session_id: String,
    pub path: PathBuf,
    pub len: u64,
    pub cursor: u64,
    pub modified: Option<SystemTime>,
}

impl SessionFile {
    pub fn pending_bytes(&self) -> u64 {
        self.len.saturating_sub(self.cursor.min(self.len))
    }
}

#[derive(Clone, Debug)]
pub struct Outbox {
    dir: PathBuf,
}

/// True when the file is not empty and its last byte is not a newline: an earlier write
/// was cut short. Costs one `seek` and one one-byte `read` per append.
///
/// While another process is in the middle of its own append this can also be true for a
/// moment (the file grows page by page). The newline added then lands after that complete
/// line, as an empty line, which every reader skips.
fn ends_mid_line(file: &mut std::fs::File) -> bool {
    let mut last = [0u8; 1];
    match file.seek(SeekFrom::End(-1)) {
        Ok(_) => file.read_exact(&mut last).is_ok() && last[0] != b'\n',
        // An empty file: there is no byte before the end.
        Err(_) => false,
    }
}

/// Encode a session id into a safe file-name stem. `None` when it is empty or too long.
pub fn encode_name(session_id: &str) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(session_id.len());
    for b in session_id.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (out.len() <= MAX_NAME_LEN).then_some(out)
}

/// Inverse of [`encode_name`].
pub fn decode_name(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = name.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl Outbox {
    pub fn new(dirs: &Dirs) -> Outbox {
        Outbox {
            dir: dirs.outbox_dir(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, session_id: &str, ext: &str) -> Option<PathBuf> {
        encode_name(session_id).map(|n| self.dir.join(format!("{n}.{ext}")))
    }

    pub fn events_path(&self, session_id: &str) -> Option<PathBuf> {
        self.file(session_id, "jsonl")
    }

    pub fn lock_path(&self, session_id: &str) -> Option<PathBuf> {
        self.file(session_id, "lock")
    }

    /// True when the session already has recorded events.
    pub fn exists(&self, session_id: &str) -> bool {
        self.events_path(session_id).is_some_and(|p| p.exists())
    }

    /// Append events as one write. Creates the outbox folder on first use.
    pub fn append(&self, session_id: &str, events: &[SessionEvent]) -> std::io::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let path = self
            .events_path(session_id)
            .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
        let mut buf = Vec::with_capacity(256 * events.len());
        for ev in events {
            serde_json::to_writer(&mut buf, ev).map_err(std::io::Error::other)?;
            buf.push(b'\n');
        }
        let open = || {
            paths::private_open_options()
                .read(true)
                .append(true)
                .create(true)
                .open(&path)
        };
        let mut file = match open() {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                paths::create_private_dir(&self.dir)?;
                open()?
            }
            Err(e) => return Err(e),
        };
        if ends_mid_line(&mut file) {
            buf.insert(0, b'\n');
        }
        file.write_all(&buf)
    }

    /// All complete events of a session, in file order. Unreadable lines are skipped.
    pub fn read_events(&self, session_id: &str) -> Vec<SessionEvent> {
        let Some(path) = self.events_path(session_id) else {
            return Vec::new();
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return Vec::new();
        };
        let complete = match bytes.iter().rposition(|b| *b == b'\n') {
            Some(end) => &bytes[..end],
            None => &[][..],
        };
        complete
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .filter_map(|l| serde_json::from_slice::<SessionEvent>(l).ok())
            .collect()
    }

    pub fn read_meta(&self, session_id: &str) -> Option<SessionMeta> {
        let bytes = std::fs::read(self.file(session_id, "meta.json")?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn write_meta(&self, meta: &SessionMeta) -> std::io::Result<()> {
        let path = self
            .file(&meta.session_id, "meta.json")
            .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
        let bytes = serde_json::to_vec(meta).map_err(std::io::Error::other)?;
        paths::write_private_atomic(&path, &bytes)
    }

    pub fn read_narrative_state(&self, session_id: &str) -> NarrativeState {
        self.file(session_id, "narr.json")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn write_narrative_state(
        &self,
        session_id: &str,
        state: &NarrativeState,
    ) -> std::io::Result<()> {
        let path = self
            .file(session_id, "narr.json")
            .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
        let bytes = serde_json::to_vec(state).map_err(std::io::Error::other)?;
        paths::write_private_atomic(&path, &bytes)
    }

    /// Byte offset confirmed by the server (0 when nothing was sent yet).
    pub fn cursor(&self, session_id: &str) -> u64 {
        self.file(session_id, "cursor")
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    pub fn set_cursor(&self, session_id: &str, offset: u64) -> std::io::Result<()> {
        let path = self
            .file(session_id, "cursor")
            .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
        paths::write_private_atomic(&path, offset.to_string().as_bytes())
    }

    /// Read the bytes from `offset` to the end of the last complete line.
    pub fn read_from(&self, session_id: &str, offset: u64) -> std::io::Result<Vec<u8>> {
        let path = self
            .events_path(session_id)
            .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        match buf.iter().rposition(|b| *b == b'\n') {
            Some(end) => buf.truncate(end + 1),
            None => buf.clear(),
        }
        Ok(buf)
    }

    /// Every session file, most recently written first.
    pub fn sessions(&self) -> Vec<SessionFile> {
        let Ok(read) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(session_id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(decode_name)
            else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            out.push(SessionFile {
                cursor: self.cursor(&session_id),
                session_id,
                path,
                len: meta.len(),
                modified: meta.modified().ok(),
            });
        }
        out.sort_by_key(|s| std::cmp::Reverse(s.modified));
        out
    }

    /// Delete every file of a session.
    pub fn remove(&self, session_id: &str) {
        for ext in ["jsonl", "cursor", "meta.json", "narr.json", "lock"] {
            if let Some(p) = self.file(session_id, ext) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Pause markers (`worktrail-hook pause`)
// ---------------------------------------------------------------------------------------

fn pause_marker(dirs: &Dirs, session_id: &str) -> Option<PathBuf> {
    encode_name(session_id).map(|n| dirs.paused_dir().join(n))
}

pub fn is_paused(dirs: &Dirs, session_id: &str) -> bool {
    pause_marker(dirs, session_id).is_some_and(|p| p.exists())
}

pub fn set_paused(dirs: &Dirs, session_id: &str, paused: bool) -> std::io::Result<()> {
    let marker = pause_marker(dirs, session_id)
        .ok_or_else(|| std::io::Error::other("session id is empty or too long"))?;
    if paused {
        paths::create_private_dir(&dirs.paused_dir())?;
        std::fs::write(
            marker,
            workspace_core::time::fmt_ts(workspace_core::time::now_ms()),
        )
    } else {
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;

    /// A fresh scratch folder for one test. `WORKTRAIL_TEST_SCRATCH` chooses the base; the
    /// default is inside the cargo target folder, never the home folder.
    pub fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("WORKTRAIL_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/workspace-hook-unit")
            });
        let dir = base.join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn dirs(name: &str) -> Dirs {
        let base = scratch(name);
        Dirs::at(base.join("config"), base.join("state"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use workspace_core::event_kind;

    #[test]
    fn names_round_trip() {
        for id in [
            "00893aaf-19fa-41d2-8238-13269b9b3ca0",
            "abc_123",
            "a/b\\c:d e.f",
            "세션#1",
            "..",
            "%41",
        ] {
            let enc = encode_name(id).unwrap();
            assert!(
                enc.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'%'),
                "{enc}"
            );
            assert_eq!(decode_name(&enc).as_deref(), Some(id));
        }
        assert_eq!(encode_name("00893aaf-19fa"), Some("00893aaf-19fa".into()));
        assert_eq!(encode_name(""), None);
        assert_eq!(encode_name(&"x".repeat(500)), None);
    }

    #[test]
    fn append_read_and_cursor() {
        let dirs = testutil::dirs("outbox-basic");
        let ob = Outbox::new(&dirs);
        assert!(!ob.exists("s1"));
        assert!(ob.read_events("s1").is_empty());
        let a = SessionEvent::new(event_kind::PROMPT, 1_000, json!({"text": "첫 프롬프트"}));
        let b = SessionEvent::new(event_kind::COMPACT, 2_000, json!({}));
        ob.append("s1", std::slice::from_ref(&a)).unwrap();
        ob.append("s1", std::slice::from_ref(&b)).unwrap();
        assert!(ob.exists("s1"));
        assert_eq!(ob.read_events("s1"), vec![a.clone(), b.clone()]);

        // A torn last line (a crash in the middle of a write) is ignored by readers.
        let path = ob.events_path("s1").unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(b"{\"id\":\"torn").unwrap();
        assert_eq!(ob.read_events("s1").len(), 2);
        let complete = ob.read_from("s1", 0).unwrap();
        assert!(complete.ends_with(b"\n"));
        assert_eq!(complete.iter().filter(|b| **b == b'\n').count(), 2);

        assert_eq!(ob.cursor("s1"), 0);
        ob.set_cursor("s1", complete.len() as u64).unwrap();
        assert_eq!(ob.cursor("s1"), complete.len() as u64);
        assert!(
            ob.read_from("s1", complete.len() as u64)
                .unwrap()
                .is_empty()
        );

        let sessions = ob.sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "s1");
        assert_eq!(sessions[0].pending_bytes(), "{\"id\":\"torn".len() as u64);

        ob.remove("s1");
        assert!(ob.sessions().is_empty());
    }

    #[test]
    fn an_append_after_a_torn_line_starts_a_new_line() {
        let dirs = testutil::dirs("outbox-torn");
        let ob = Outbox::new(&dirs);
        let a = SessionEvent::new(event_kind::PROMPT, 1_000, json!({"text": "온전한 첫 줄"}));
        let b = SessionEvent::new(event_kind::PROMPT, 2_000, json!({"text": "찢어진 줄 다음"}));
        let c = SessionEvent::new(event_kind::COMPACT, 3_000, json!({}));
        ob.append("s1", std::slice::from_ref(&a)).unwrap();
        // A write that stopped in the middle of a line, inside a multi-byte character.
        let path = ob.events_path("s1").unwrap();
        let torn = "{\"id\":\"T\",\"ts\":\"2026-12-09T00:00:00.000Z\",\"kind\":\"prompt\",\"payload\":{\"text\":\"한";
        let cut = &torn.as_bytes()[..torn.len() - 1];
        assert!(std::str::from_utf8(cut).is_err());
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(cut)
            .unwrap();
        assert_eq!(ob.read_events("s1"), vec![a.clone()]);

        // The next events are not glued onto the fragment, and the file stays readable.
        ob.append("s1", std::slice::from_ref(&b)).unwrap();
        ob.append("s1", std::slice::from_ref(&c)).unwrap();
        assert_eq!(ob.read_events("s1"), vec![a.clone(), b.clone(), c.clone()]);
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(
            raw.iter().filter(|x| **x == b'\n').count(),
            4,
            "three events and the closed fragment; no blank line between whole events"
        );
        // What the flush would send from here covers the fragment and both later events.
        let pending = ob.read_from("s1", 0).unwrap();
        assert_eq!(pending.len(), raw.len());

        // Nothing is inserted when the file ends properly or is new.
        ob.append("s2", std::slice::from_ref(&a)).unwrap();
        ob.append("s2", std::slice::from_ref(&b)).unwrap();
        let raw = std::fs::read_to_string(ob.events_path("s2").unwrap()).unwrap();
        assert_eq!(raw.lines().count(), 2);
        assert!(!raw.contains("\n\n") && !raw.starts_with('\n'));
    }

    #[test]
    fn concurrent_appends_never_tear_lines() {
        let dirs = testutil::dirs("outbox-concurrent");
        let ob = Outbox::new(&dirs);
        const THREADS: usize = 8;
        const PER_THREAD: usize = 200;
        let handles: Vec<_> = (0..THREADS)
            .map(|t| {
                let ob = ob.clone();
                std::thread::spawn(move || {
                    for i in 0..PER_THREAD {
                        // Vary the line length so a torn write would be visible.
                        let text =
                            format!("thread {t} event {i} {}", "가".repeat((t * 37 + i) % 300));
                        let ev = SessionEvent::new(
                            event_kind::PROMPT,
                            (t * 1000 + i) as i64,
                            json!({"text": text, "t": t, "i": i}),
                        );
                        ob.append("shared", &[ev]).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let raw = std::fs::read_to_string(ob.events_path("shared").unwrap()).unwrap();
        // An append that saw another one in progress may have put an empty line between
        // two whole events (see `ends_mid_line`); no line is ever cut or merged.
        assert_eq!(
            raw.lines().filter(|l| !l.is_empty()).count(),
            THREADS * PER_THREAD
        );
        assert!(
            raw.lines()
                .filter(|l| !l.is_empty())
                .all(|l| serde_json::from_str::<SessionEvent>(l).is_ok())
        );
        let events = ob.read_events("shared");
        assert_eq!(events.len(), THREADS * PER_THREAD, "every line parses");
        let mut seen = std::collections::HashSet::new();
        for ev in &events {
            assert!(seen.insert((
                ev.payload["t"].as_u64().unwrap(),
                ev.payload["i"].as_u64().unwrap()
            )));
        }
        let ids: std::collections::HashSet<&str> = events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids.len(), events.len(), "event ids are unique");
    }

    #[test]
    fn meta_state_and_pause_markers() {
        let dirs = testutil::dirs("outbox-meta");
        let ob = Outbox::new(&dirs);
        assert_eq!(ob.read_meta("s"), None);
        let meta = SessionMeta {
            session_id: "s".into(),
            root: "/work/x".into(),
            project: "x".into(),
            started_at: "2026-12-09T00:00:00.000Z".into(),
            start_sha: Some("abc".into()),
            baseline_dirty: Some(vec!["README.md".into()]),
        };
        ob.write_meta(&meta).unwrap();
        assert_eq!(ob.read_meta("s"), Some(meta));

        assert_eq!(ob.read_narrative_state("s"), NarrativeState::default());
        let st = NarrativeState {
            last_request_ms: Some(5),
            requests: 1,
        };
        ob.write_narrative_state("s", &st).unwrap();
        assert_eq!(ob.read_narrative_state("s"), st);

        assert!(!is_paused(&dirs, "s"));
        set_paused(&dirs, "s", true).unwrap();
        assert!(is_paused(&dirs, "s"));
        assert!(!is_paused(&dirs, "other"));
        set_paused(&dirs, "s", false).unwrap();
        set_paused(&dirs, "s", false).unwrap();
        assert!(!is_paused(&dirs, "s"));
    }
}
