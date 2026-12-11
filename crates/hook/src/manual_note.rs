//! `kjko-workspace-hook note "text"`: a hand-written journal entry for today (the `note` skill).
//!
//! The note is posted to `POST /api/v1/items` as a manual entry. When the server cannot be
//! reached it is kept in `<state>/notes-pending.jsonl` and sent by the next `flush --all`.
//!
//! Files (all in the state folder):
//! - `notes-pending.jsonl`: one request body per line, appended by `note`;
//! - `notes-sending.jsonl`: the lines a sender has taken over and not yet delivered;
//! - `notes-rejected.jsonl`: notes the server refused for good (kept for the owner to see);
//! - `notes.lock`: held for the moment a line is appended or the queue is taken over;
//! - `notes-sending.lock`: held by the one sender while it posts.
//!
//! A sender takes the queue over by renaming it, so a note queued while it is posting (up
//! to ten seconds each) lands in a new `notes-pending.jsonl` and is never overwritten.

use crate::config::Config;
use crate::http;
use crate::paths::Dirs;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use workspace_core::text::{first_line, truncate_chars};

const TIMEOUT: Duration = Duration::from_secs(10);

fn pending_file(dirs: &Dirs) -> PathBuf {
    dirs.state.join("notes-pending.jsonl")
}

fn sending_file(dirs: &Dirs) -> PathBuf {
    dirs.state.join("notes-sending.jsonl")
}

pub fn rejected_file(dirs: &Dirs) -> PathBuf {
    dirs.state.join("notes-rejected.jsonl")
}

fn open_lock(dirs: &Dirs, name: &str) -> Option<std::fs::File> {
    crate::paths::private_open_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dirs.state.join(name))
        .ok()
}

/// Run `f` while holding the queue lock. Without lock support the work is done anyway.
fn with_queue_lock<T>(dirs: &Dirs, f: impl FnOnce() -> T) -> T {
    let lock = open_lock(dirs, "notes.lock");
    if let Some(l) = &lock {
        let _ = l.lock();
    }
    f()
}

fn append_lines(path: &std::path::Path, lines: &[&str]) -> std::io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let mut text = lines.join("\n");
    text.push('\n');
    crate::paths::private_open_options()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// The request body for a note.
pub fn note_body(text: &str, project: Option<&str>, now_ms: i64) -> Value {
    let text = workspace_core::redact(text.trim());
    let now = workspace_core::time::fmt_ts(now_ms);
    json!({
        "kind": "entry",
        "title": truncate_chars(first_line(&text), 80),
        "body_md": text,
        "project": project,
        "status": "final",
        "source": "manual",
        "start_at": now,
        "end_at": now,
    })
}

/// Why a note was not stored by the server.
#[derive(Debug, PartialEq)]
enum PostError {
    /// No answer, a server error, or a refusal that can change (a rejected token, a wrong
    /// address, rate limiting): try again later.
    Later(String),
    /// The server read the note and will not take it however often it is sent
    /// (400, 413, 422).
    Rejected(String),
}

fn post(cfg: &Config, body: &Value) -> Result<(), PostError> {
    let (server, token) = cfg.endpoint().ok_or_else(|| {
        PostError::Later(
            "서버 주소와 토큰이 설정되지 않았습니다 (kjko-workspace-hook login)".into(),
        )
    })?;
    let url = format!("{}/api/v1/items", server.trim_end_matches('/'));
    let resp = http::post_json(&url, token, body.to_string().as_bytes(), TIMEOUT)
        .map_err(PostError::Later)?;
    // Only the item the server created counts (see the flush: a bare 200 proves nothing).
    let created = (resp.status == 201 || resp.status == 200)
        && serde_json::from_str::<Value>(&resp.body)
            .is_ok_and(|v| v.get("id").is_some_and(Value::is_string));
    if created {
        return Ok(());
    }
    let text = format!(
        "서버 응답 {}: {}",
        resp.status,
        resp.body.chars().take(200).collect::<String>()
    );
    match resp.status {
        400 | 413 | 422 => Err(PostError::Rejected(text)),
        _ => Err(PostError::Later(text)),
    }
}

/// Outcome of `note`.
#[derive(Debug, PartialEq)]
pub enum NoteOutcome {
    Sent,
    /// Kept locally; the string says why.
    Queued(String),
    /// The server refused the note for good. It is not queued; the text is kept in
    /// `notes-rejected.jsonl` so that it is not lost.
    Rejected(String),
}

/// Send a note, or queue it when the server cannot take it now.
pub fn add_note(dirs: &Dirs, cfg: &Config, body: &Value) -> std::io::Result<NoteOutcome> {
    match post(cfg, body) {
        Ok(()) => Ok(NoteOutcome::Sent),
        Err(PostError::Rejected(reason)) => {
            crate::paths::create_private_dir(&dirs.state)?;
            append_lines(&rejected_file(dirs), &[&body.to_string()])?;
            Ok(NoteOutcome::Rejected(reason))
        }
        Err(PostError::Later(reason)) => {
            crate::paths::create_private_dir(&dirs.state)?;
            let line = body.to_string();
            with_queue_lock(dirs, || append_lines(&pending_file(dirs), &[&line]))?;
            Ok(NoteOutcome::Queued(reason))
        }
    }
}

fn count_lines(path: PathBuf) -> usize {
    std::fs::read(path)
        .map(|t| {
            t.split(|b| *b == b'\n')
                .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
                .count()
        })
        .unwrap_or(0)
}

/// Number of notes waiting to be sent.
pub fn pending_count(dirs: &Dirs) -> usize {
    count_lines(pending_file(dirs)) + count_lines(sending_file(dirs))
}

/// Try to send queued notes. Returns `(sent, still_pending)`.
pub fn send_pending(dirs: &Dirs, cfg: &Config) -> (usize, usize) {
    send_pending_with(dirs, &|body| post(cfg, body))
}

fn send_pending_with(
    dirs: &Dirs,
    post: &dyn Fn(&Value) -> Result<(), PostError>,
) -> (usize, usize) {
    if pending_count(dirs) == 0 {
        return (0, 0);
    }
    // One sender at a time, so a note is not posted twice by parallel flushes.
    let Some(sender) = open_lock(dirs, "notes-sending.lock") else {
        return (0, pending_count(dirs));
    };
    if sender.try_lock().is_err() {
        return (0, pending_count(dirs));
    }
    // Take the queue over. Notes added from now on go to a new pending file.
    let (pending, sending) = (pending_file(dirs), sending_file(dirs));
    with_queue_lock(dirs, || {
        if !pending.exists() {
            return;
        }
        if !sending.exists() {
            let _ = std::fs::rename(&pending, &sending);
        } else if let Ok(text) = std::fs::read_to_string(&pending) {
            // An earlier sender left lines behind: put the new ones after them.
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            if append_lines(&sending, &lines).is_ok() {
                let _ = std::fs::remove_file(&pending);
            }
        }
    });
    let text = String::from_utf8_lossy(&std::fs::read(&sending).unwrap_or_default()).into_owned();
    let mut sent = 0;
    let mut keep: Vec<&str> = Vec::new();
    let mut rejected: Vec<&str> = Vec::new();
    let mut down = false;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if down {
            keep.push(line);
            continue;
        }
        let Ok(body) = serde_json::from_str::<Value>(line) else {
            // Not a note (a damaged line): it can never be sent and must not block the rest.
            crate::log::log(dirs, "note", "dropped an unreadable queued note");
            continue;
        };
        match post(&body) {
            Ok(()) => sent += 1,
            Err(PostError::Rejected(why)) => {
                crate::log::log(dirs, "note", &format!("note refused by the server: {why}"));
                rejected.push(line);
            }
            Err(PostError::Later(_)) => {
                // The server is assumed down: keep this one and the rest untouched.
                down = true;
                keep.push(line);
            }
        }
    }
    if !rejected.is_empty() {
        let _ = append_lines(&rejected_file(dirs), &rejected);
    }
    if keep.is_empty() {
        let _ = std::fs::remove_file(&sending);
    } else {
        let mut body = keep.join("\n");
        body.push('\n');
        let _ = crate::paths::write_private_atomic(&sending, body.as_bytes());
    }
    (sent, pending_count(dirs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::testutil;

    #[test]
    fn note_body_has_title_and_redacted_text() {
        let b = note_body(
            "  배포 전 확인할 것\nAPI_KEY=abcd1234efgh5678 교체\n",
            Some("shop-api"),
            0,
        );
        assert_eq!(b["kind"], "entry");
        assert_eq!(b["title"], "배포 전 확인할 것");
        assert_eq!(b["project"], "shop-api");
        assert_eq!(b["source"], "manual");
        assert!(!b["body_md"].as_str().unwrap().contains("abcd1234efgh5678"));
        assert_eq!(note_body("x", None, 0)["project"], Value::Null);
    }

    #[test]
    fn unreachable_server_queues_the_note() {
        let dirs = testutil::dirs("notes-queue");
        let cfg = Config {
            server: Some("http://127.0.0.1:9".into()),
            token: Some("t".into()),
            ..Default::default()
        };
        let body = note_body("메모 하나", None, 0);
        assert!(matches!(
            add_note(&dirs, &cfg, &body).unwrap(),
            NoteOutcome::Queued(_)
        ));
        assert!(matches!(
            add_note(&dirs, &Config::default(), &body).unwrap(),
            NoteOutcome::Queued(_)
        ));
        assert_eq!(pending_count(&dirs), 2);
        // Still down: nothing is lost.
        assert_eq!(send_pending(&dirs, &cfg), (0, 2));
        assert_eq!(pending_count(&dirs), 2);
        assert_eq!(
            send_pending(&dirs, &cfg),
            (0, 2),
            "and again, from the taken-over file"
        );
    }

    #[test]
    fn a_note_queued_while_the_sender_is_posting_is_not_lost() {
        let dirs = testutil::dirs("notes-race");
        let offline = Config::default();
        for text in ["첫째", "둘째"] {
            add_note(&dirs, &offline, &note_body(text, None, 0)).unwrap();
        }
        // The sender is in the middle of its (slow) POSTs when a third note is queued.
        let posted = std::cell::RefCell::new(Vec::new());
        let result = send_pending_with(&dirs, &|body| {
            if posted.borrow().is_empty() {
                add_note(&dirs, &offline, &note_body("보내는 중에 쓴 메모", None, 0)).unwrap();
            }
            posted
                .borrow_mut()
                .push(body["body_md"].as_str().unwrap().to_string());
            Ok(())
        });
        assert_eq!(*posted.borrow(), vec!["첫째", "둘째"]);
        assert_eq!(result, (2, 1), "two sent, the new one still waiting");
        let left = std::fs::read_to_string(pending_file(&dirs)).unwrap();
        assert!(left.contains("보내는 중에 쓴 메모"));
        // The next run sends it.
        assert_eq!(send_pending_with(&dirs, &|_| Ok(())), (1, 0));
        assert_eq!(pending_count(&dirs), 0);
        assert!(!pending_file(&dirs).exists() && !sending_file(&dirs).exists());
    }

    #[test]
    fn a_bad_line_or_a_refused_note_does_not_block_the_queue() {
        let dirs = testutil::dirs("notes-stuck");
        let offline = Config::default();
        add_note(&dirs, &offline, &note_body("거부될 메모", None, 0)).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(pending_file(&dirs))
            .unwrap()
            .write_all(b"this is not json\n")
            .unwrap();
        add_note(&dirs, &offline, &note_body("정상 메모", None, 0)).unwrap();
        add_note(
            &dirs,
            &offline,
            &note_body("서버가 잠깐 죽었을 때의 메모", None, 0),
        )
        .unwrap();
        add_note(&dirs, &offline, &note_body("그 뒤의 메모", None, 0)).unwrap();

        let result = send_pending_with(&dirs, &|body| match body["body_md"].as_str().unwrap() {
            "거부될 메모" => Err(PostError::Rejected("서버 응답 422".into())),
            "정상 메모" => Ok(()),
            _ => Err(PostError::Later("서버 응답 503".into())),
        });
        assert_eq!(
            result,
            (1, 2),
            "one sent; the two after the outage wait in order"
        );
        // The refused note is set aside where the owner can find it, not retried forever.
        let rejected = std::fs::read_to_string(rejected_file(&dirs)).unwrap();
        assert!(rejected.contains("거부될 메모") && rejected.lines().count() == 1);
        let waiting = std::fs::read_to_string(sending_file(&dirs)).unwrap();
        let waiting: Vec<&str> = waiting.lines().collect();
        assert_eq!(waiting.len(), 2);
        assert!(
            waiting[0].contains("서버가 잠깐 죽었을 때의 메모")
                && waiting[1].contains("그 뒤의 메모")
        );
        // Once the server is back the rest goes out.
        assert_eq!(send_pending_with(&dirs, &|_| Ok(())), (2, 0));
    }
}
