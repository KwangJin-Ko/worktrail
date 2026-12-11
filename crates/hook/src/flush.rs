//! Send unsent outbox lines to the server (design 7.1 step 2, 7.4).
//!
//! - Lines are sent in file order, in batches. The cursor of a session advances only after
//!   the server confirmed a batch: status `200` AND the body of the ingest endpoint
//!   (`accepted`, `duplicates`, `entry_ids`). Anything else that answers 200 (a captive
//!   portal, a parked proxy, another service on that port) is not a confirmation. A failure
//!   leaves everything in place for the next attempt (next Stop or next SessionStart).
//!   There is no timer.
//! - Each session has a lock file; two flushes never work on the same session at once, and a
//!   flush that finds the lock taken waits for it (the other flush may have read the file
//!   before the newest line was appended).
//! - Re-sending is harmless: every event carries a ULID and the server ignores duplicates.

use crate::config::Config;
use crate::http;
use crate::outbox::Outbox;
use crate::paths::Dirs;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime};

/// At most this many events per request (the server accepts 5000).
const MAX_BATCH_EVENTS: usize = 500;
/// At most this many body bytes per request (the server accepts 8 MB).
const MAX_BATCH_BYTES: usize = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a flush waits for another flush that holds the session lock.
const SESSION_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Result of flushing one session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionFlush {
    /// Events the server confirmed in this run (new + duplicates).
    pub sent: u64,
    pub accepted: u64,
    pub duplicates: u64,
    pub entry_ids: Vec<String>,
    /// Lines that were not valid JSON and were skipped.
    pub skipped_lines: u64,
}

/// Why a session could not be flushed.
#[derive(Clone, Debug, PartialEq)]
pub enum FlushError {
    /// No server address or token saved yet.
    NotConfigured,
    /// Another flush is working on this session right now. Not a failure: that flush sends
    /// the lines.
    Busy,
    /// No HTTP answer at all (connection refused, timeout, name lookup, unsupported scheme).
    Unreachable(String),
    /// The server answered with an error status.
    Refused { status: u16, body: String },
    /// Status 200, but the body is not the answer of the ingest endpoint.
    NotConfirmed(String),
    /// A problem on this machine (file access, unusable session id).
    Local(String),
}

impl FlushError {
    /// True when every other session would fail the same way, so `flush --all` stops.
    fn affects_every_session(&self) -> bool {
        matches!(
            self,
            FlushError::NotConfigured | FlushError::Unreachable(_) | FlushError::NotConfirmed(_)
        )
    }
}

impl std::fmt::Display for FlushError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlushError::NotConfigured => {
                f.write_str("서버 주소와 토큰이 설정되지 않았습니다 (kjko-workspace-hook login)")
            }
            FlushError::Busy => f.write_str("다른 전송이 이 세션을 처리하는 중입니다"),
            FlushError::Unreachable(e) => write!(f, "서버에 연결하지 못했습니다: {e}"),
            FlushError::Refused { status, body } => {
                let hint = if *status == 401 {
                    " (토큰이 거부되었습니다. kjko-workspace-hook login 으로 다시 설정하세요)"
                } else {
                    ""
                };
                write!(f, "서버 응답 {status}{hint}: {body}")
            }
            FlushError::NotConfirmed(body) => write!(
                f,
                "서버가 200으로 답했지만 kjko's workspace 의 응답이 아닙니다. 서버 주소를 확인하세요: {body}"
            ),
            FlushError::Local(e) => f.write_str(e),
        }
    }
}

/// The ingest answer for a batch of `sent` events, or `None` when the body is something
/// else. All three fields must be there with the right types, and the server cannot have
/// counted more events than were sent.
fn confirmation(body: &str, sent: u64) -> Option<workspace_core::IngestResponse> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let accepted = v.get("accepted")?.as_u64()?;
    let duplicates = v.get("duplicates")?.as_u64()?;
    let entry_ids = v
        .get("entry_ids")?
        .as_array()?
        .iter()
        .map(|id| id.as_str().map(String::from))
        .collect::<Option<Vec<String>>>()?;
    if accepted.checked_add(duplicates)? > sent {
        return None;
    }
    Some(workspace_core::IngestResponse {
        accepted: u32::try_from(accepted).ok()?,
        duplicates: u32::try_from(duplicates).ok()?,
        entry_ids,
    })
}

/// Result of `flush --all`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlushReport {
    pub sessions_with_pending: usize,
    pub sessions_flushed: usize,
    /// Sessions another flush was working on; left to that flush.
    pub sessions_busy: usize,
    pub sent: u64,
    pub accepted: u64,
    pub duplicates: u64,
    pub errors: Vec<String>,
    pub pruned: usize,
}

/// Last flush outcome, kept for `kjko-workspace-hook status`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct FlushStatus {
    pub last_ok_at: Option<String>,
    pub last_error_at: Option<String>,
    pub last_error: Option<String>,
}

impl FlushStatus {
    pub fn load(dirs: &Dirs) -> FlushStatus {
        std::fs::read(dirs.flush_status_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, dirs: &Dirs) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = crate::paths::write_private_atomic(&dirs.flush_status_file(), &bytes);
        }
    }
}

fn record_status(dirs: &Dirs, error: Option<&str>) {
    let mut st = FlushStatus::load(dirs);
    let now = workspace_core::time::fmt_ts(workspace_core::time::now_ms());
    match error {
        None => {
            st.last_ok_at = Some(now);
            st.last_error = None;
            st.last_error_at = None;
        }
        Some(e) => {
            st.last_error_at = Some(now);
            st.last_error = Some(e.to_string());
        }
    }
    st.save(dirs);
}

/// Take the session lock, waiting up to `wait`. `None` when it stayed busy.
fn lock_session(outbox: &Outbox, session_id: &str, wait: Duration) -> Option<std::fs::File> {
    let path = outbox.lock_path(session_id)?;
    let file = crate::paths::private_open_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .ok()?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            // A file system without lock support: go on without the lock. Duplicates are
            // harmless and the cursor only ever moves to offsets the server confirmed.
            Err(std::fs::TryLockError::Error(_)) => return Some(file),
        }
    }
}

/// One batch: the request body and how many file bytes and events it covers.
struct Batch {
    body: Vec<u8>,
    bytes: usize,
    events: u64,
    skipped: u64,
}

/// Cut the next batch from `data` (complete lines). Lines are copied into the request as
/// they are; each one is validated as JSON first so one bad line cannot spoil the body.
fn next_batch(data: &[u8]) -> Batch {
    let mut body = Vec::with_capacity(data.len().min(MAX_BATCH_BYTES) + 64);
    body.extend_from_slice(b"{\"client_version\":");
    body.extend_from_slice(
        serde_json::to_string(crate::CLIENT_VERSION)
            .unwrap_or_default()
            .as_bytes(),
    );
    body.extend_from_slice(b",\"events\":[");
    let (mut bytes, mut events, mut skipped) = (0usize, 0u64, 0u64);
    for line in data.split_inclusive(|b| *b == b'\n') {
        if events > 0
            && (events as usize >= MAX_BATCH_EVENTS || body.len() + line.len() > MAX_BATCH_BYTES)
        {
            break;
        }
        bytes += line.len();
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        if text.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let valid =
            text.first() == Some(&b'{') && serde_json::from_slice::<IgnoredAny>(text).is_ok();
        if !valid {
            skipped += 1;
            continue;
        }
        if events > 0 {
            body.push(b',');
        }
        body.extend_from_slice(text);
        events += 1;
    }
    body.extend_from_slice(b"]}");
    Batch {
        body,
        bytes,
        events,
        skipped,
    }
}

fn ingest_url(server: &str, session_id: &str) -> String {
    format!(
        "{}/api/v1/ingest/claude-code/sessions/{}/events",
        server.trim_end_matches('/'),
        http::encode_path_segment(session_id)
    )
}

/// Flush one session. `Ok` also when there was nothing to send.
pub fn flush_session(
    dirs: &Dirs,
    cfg: &Config,
    session_id: &str,
    lock_wait: Duration,
) -> Result<SessionFlush, FlushError> {
    let (server, token) = cfg.endpoint().ok_or(FlushError::NotConfigured)?;
    if session_id.contains('#') {
        return Err(FlushError::Local(format!(
            "세션 ID에 '#'이 있어 보낼 수 없습니다: {session_id}"
        )));
    }
    let outbox = Outbox::new(dirs);
    if !outbox.exists(session_id) {
        return Ok(SessionFlush::default());
    }
    let _lock = lock_session(&outbox, session_id, lock_wait).ok_or(FlushError::Busy)?;
    let url = ingest_url(server, session_id);
    let local = |e: std::io::Error| FlushError::Local(e.to_string());
    let mut out = SessionFlush::default();
    loop {
        let len =
            std::fs::metadata(outbox.events_path(session_id).ok_or_else(|| {
                FlushError::Local("세션 ID를 파일 이름으로 쓸 수 없습니다".into())
            })?)
            .map(|m| m.len())
            .unwrap_or(0);
        let mut cursor = outbox.cursor(session_id);
        if cursor > len {
            // The file was replaced; start over (duplicates are ignored by the server).
            cursor = 0;
        }
        let data = outbox.read_from(session_id, cursor).map_err(local)?;
        if data.is_empty() {
            return Ok(out);
        }
        let mut offset = 0usize;
        while offset < data.len() {
            let batch = next_batch(&data[offset..]);
            if batch.bytes == 0 {
                break;
            }
            if batch.events > 0 {
                let resp = http::post_json(&url, token, &batch.body, REQUEST_TIMEOUT)
                    .map_err(FlushError::Unreachable)?;
                let shown = || resp.body.chars().take(200).collect::<String>();
                if resp.status != 200 {
                    return Err(FlushError::Refused {
                        status: resp.status,
                        body: shown(),
                    });
                }
                // Only the ingest endpoint's own answer moves the cursor.
                let parsed = confirmation(&resp.body, batch.events)
                    .ok_or_else(|| FlushError::NotConfirmed(shown()))?;
                out.sent += batch.events;
                out.accepted += u64::from(parsed.accepted);
                out.duplicates += u64::from(parsed.duplicates);
                if !parsed.entry_ids.is_empty() {
                    out.entry_ids = parsed.entry_ids;
                }
            }
            out.skipped_lines += batch.skipped;
            offset += batch.bytes;
            outbox
                .set_cursor(session_id, cursor + offset as u64)
                .map_err(local)?;
        }
        // Loop: lines appended while we were sending are picked up before the lock is released.
    }
}

/// Flush one session and record the outcome for `status`. Used by the detached flush.
pub fn flush_session_logged(
    dirs: &Dirs,
    cfg: &Config,
    session_id: &str,
) -> Result<SessionFlush, FlushError> {
    let result = flush_session(dirs, cfg, session_id, SESSION_LOCK_WAIT);
    match &result {
        Ok(r) if r.sent > 0 => record_status(dirs, None),
        Ok(_) => {}
        // The other flush reports its own outcome; this is not a failed delivery.
        Err(FlushError::Busy) => crate::log::log(
            dirs,
            "flush",
            &format!("{session_id}: {}", FlushError::Busy),
        ),
        Err(e) => {
            record_status(dirs, Some(&e.to_string()));
            crate::log::log(dirs, "flush", &format!("{session_id}: {e}"));
        }
    }
    result
}

/// Flush every session that has unsent lines, then delete old, fully sent session files.
pub fn flush_all(dirs: &Dirs, cfg: &Config) -> FlushReport {
    flush_all_waiting(dirs, cfg, SESSION_LOCK_WAIT)
}

fn flush_all_waiting(dirs: &Dirs, cfg: &Config, lock_wait: Duration) -> FlushReport {
    let outbox = Outbox::new(dirs);
    let mut report = FlushReport::default();
    if cfg.endpoint().is_none() {
        report.errors.push(FlushError::NotConfigured.to_string());
        return report;
    }
    for s in outbox.sessions() {
        if s.pending_bytes() == 0 {
            continue;
        }
        report.sessions_with_pending += 1;
        match flush_session(dirs, cfg, &s.session_id, lock_wait) {
            Ok(r) => {
                report.sessions_flushed += 1;
                report.sent += r.sent;
                report.accepted += r.accepted;
                report.duplicates += r.duplicates;
            }
            Err(FlushError::Busy) => {
                // Another flush has this session; go on with the others.
                report.sessions_busy += 1;
            }
            Err(e) => {
                crate::log::log(dirs, "flush", &format!("{}: {e}", s.session_id));
                report.errors.push(format!("{}: {e}", s.session_id));
                if e.affects_every_session() {
                    // The server is down or is not ours: trying the remaining sessions
                    // would only wait for the same timeout again.
                    break;
                }
            }
        }
    }
    if let Some(e) = report.errors.first() {
        record_status(dirs, Some(e));
    } else if report.sent > 0 {
        record_status(dirs, None);
    }
    report.pruned = prune(&outbox, cfg.retain_days);
    report
}

/// Delete session files that are fully sent and older than `retain_days`. Returns how many.
pub fn prune(outbox: &Outbox, retain_days: u32) -> usize {
    if retain_days == 0 {
        return 0;
    }
    let max_age = Duration::from_secs(u64::from(retain_days) * 86_400);
    let now = SystemTime::now();
    let mut removed = 0;
    for s in outbox.sessions() {
        let old = s
            .modified
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > max_age);
        // Fully sent, or all that is left is a torn fragment no flush will ever send.
        let nothing_to_send = s.pending_bytes() == 0
            || outbox
                .read_from(&s.session_id, s.cursor)
                .is_ok_and(|rest| rest.is_empty());
        if old && nothing_to_send {
            outbox.remove(&s.session_id);
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::testutil;
    use serde_json::{Value, json};
    use workspace_core::{SessionEvent, event_kind};

    #[test]
    fn batches_respect_limits_and_skip_bad_lines() {
        let mut data = Vec::new();
        for i in 0..(MAX_BATCH_EVENTS + 10) {
            let ev = SessionEvent::new(
                event_kind::PROMPT,
                i as i64,
                json!({"text": format!("p{i}")}),
            );
            data.extend_from_slice(serde_json::to_string(&ev).unwrap().as_bytes());
            data.push(b'\n');
            if i == 3 {
                data.extend_from_slice(b"this is not json\n\n{\"broken\": \n");
            }
        }
        let first = next_batch(&data);
        assert_eq!(first.events, MAX_BATCH_EVENTS as u64);
        assert_eq!(first.skipped, 2);
        let body: Value = serde_json::from_slice(&first.body).expect("the body is valid JSON");
        assert_eq!(body["client_version"], crate::CLIENT_VERSION);
        assert_eq!(body["events"].as_array().unwrap().len(), MAX_BATCH_EVENTS);
        assert_eq!(body["events"][4]["payload"]["text"], "p4");

        let second = next_batch(&data[first.bytes..]);
        assert_eq!(second.events, 10);
        assert_eq!(first.bytes + second.bytes, data.len());
        let empty = next_batch(b"");
        assert_eq!((empty.bytes, empty.events), (0, 0));
    }

    #[test]
    fn a_huge_line_still_goes_out_alone() {
        let big = SessionEvent::new(
            event_kind::PROMPT,
            0,
            json!({"text": "x".repeat(MAX_BATCH_BYTES + 10)}),
        );
        let small = SessionEvent::new(event_kind::PROMPT, 1, json!({"text": "y"}));
        let mut data = serde_json::to_vec(&big).unwrap();
        data.push(b'\n');
        let big_len = data.len();
        data.extend_from_slice(&serde_json::to_vec(&small).unwrap());
        data.push(b'\n');
        let b = next_batch(&data);
        assert_eq!((b.events, b.bytes), (1, big_len));
    }

    #[test]
    fn without_login_nothing_is_sent_and_nothing_is_lost() {
        let dirs = testutil::dirs("flush-nologin");
        let outbox = Outbox::new(&dirs);
        outbox
            .append(
                "s1",
                &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))],
            )
            .unwrap();
        let cfg = Config::default();
        assert!(flush_session(&dirs, &cfg, "s1", Duration::from_millis(10)).is_err());
        let report = flush_all(&dirs, &cfg);
        assert_eq!(report.sent, 0);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(outbox.cursor("s1"), 0);
        assert_eq!(outbox.read_events("s1").len(), 1);
    }

    #[test]
    fn server_down_keeps_the_cursor() {
        let dirs = testutil::dirs("flush-down");
        let outbox = Outbox::new(&dirs);
        outbox
            .append(
                "s1",
                &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))],
            )
            .unwrap();
        let cfg = Config {
            server: Some("http://127.0.0.1:9".into()),
            token: Some("kjko_x".into()),
            ..Default::default()
        };
        let err = flush_session_logged(&dirs, &cfg, "s1").unwrap_err();
        assert!(matches!(err, FlushError::Unreachable(_)), "{err:?}");
        assert!(!err.to_string().is_empty());
        assert_eq!(outbox.cursor("s1"), 0, "nothing is marked as sent");
        let st = FlushStatus::load(&dirs);
        assert!(st.last_error.is_some() && st.last_ok_at.is_none());
        assert!(
            std::fs::read_to_string(dirs.log_file())
                .unwrap()
                .contains("[flush] s1")
        );
        // An unknown session is simply nothing to do.
        assert_eq!(
            flush_session(&dirs, &cfg, "nope", Duration::from_millis(10)),
            Ok(SessionFlush::default())
        );
    }

    /// A one-thread HTTP server that answers the given `(status line, content type, body)`
    /// responses in order, one per connection. Returns its base URL and a handle that
    /// yields the request bodies it received.
    fn canned_server(
        responses: Vec<(&'static str, &'static str, String)>,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut bodies = Vec::new();
            for (status, content_type, body) in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let mut request = vec![0u8; length];
                reader.read_exact(&mut request).unwrap();
                bodies.push(String::from_utf8_lossy(&request).into_owned());
                let mut stream = reader.into_inner();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            bodies
        });
        (url, handle)
    }

    fn cfg_for(url: &str) -> Config {
        Config {
            server: Some(url.to_string()),
            token: Some("kjko_x".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_200_that_is_not_the_ingest_answer_does_not_move_the_cursor() {
        let dirs = testutil::dirs("flush-not-ours");
        let outbox = Outbox::new(&dirs);
        outbox
            .append(
                "s1",
                &[
                    SessionEvent::new(event_kind::PROMPT, 0, json!({"text": "하나"})),
                    SessionEvent::new(event_kind::COMPACT, 1, json!({})),
                ],
            )
            .unwrap();
        let ok_body = json!({"accepted": 2, "duplicates": 0, "entry_ids": ["01J"]}).to_string();
        let (url, server) = canned_server(vec![
            // A captive portal or a parked reverse proxy.
            (
                "200 OK",
                "text/html",
                "<html>Sign in to Wi-Fi</html>".into(),
            ),
            // Some other JSON service on that port.
            ("200 OK", "application/json", r#"{"ok":true}"#.into()),
            ("200 OK", "application/json", "[]".into()),
            // Right keys, wrong types; and more events than were sent.
            (
                "200 OK",
                "application/json",
                r#"{"accepted":"2","duplicates":0,"entry_ids":[]}"#.into(),
            ),
            (
                "200 OK",
                "application/json",
                r#"{"accepted":3,"duplicates":0,"entry_ids":[]}"#.into(),
            ),
            ("200 OK", "application/json", ok_body),
        ]);
        let cfg = cfg_for(&url);
        for _ in 0..5 {
            let err = flush_session(&dirs, &cfg, "s1", Duration::from_millis(10)).unwrap_err();
            assert!(matches!(err, FlushError::NotConfirmed(_)), "{err:?}");
            assert_eq!(outbox.cursor("s1"), 0, "nothing is marked as sent");
        }
        // The real answer is accepted, and only then does the cursor move.
        let done = flush_session(&dirs, &cfg, "s1", Duration::from_millis(10)).unwrap();
        assert_eq!((done.sent, done.accepted, done.duplicates), (2, 2, 0));
        assert_eq!(done.entry_ids, vec!["01J"]);
        assert_eq!(outbox.sessions()[0].pending_bytes(), 0);
        // Every attempt carried both events again.
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 6);
        for r in &requests {
            let v: Value = serde_json::from_str(r).unwrap();
            assert_eq!(v["events"].as_array().unwrap().len(), 2);
        }
    }

    #[test]
    fn confirmation_requires_the_ingest_shape() {
        let ok = |b: &str, sent: u64| confirmation(b, sent).is_some();
        assert!(ok(r#"{"accepted":1,"duplicates":1,"entry_ids":["a"]}"#, 2));
        assert!(ok(
            r#"{"accepted":0,"duplicates":0,"entry_ids":[],"future":1}"#,
            2
        ));
        // The server skips events without an id or a kind, so fewer than sent is fine.
        assert!(ok(r#"{"accepted":1,"duplicates":0,"entry_ids":[]}"#, 5));
        for bad in [
            "",
            "OK",
            "<html></html>",
            "null",
            "{}",
            r#"{"accepted":1,"duplicates":0}"#,
            r#"{"accepted":1,"entry_ids":[]}"#,
            r#"{"accepted":-1,"duplicates":0,"entry_ids":[]}"#,
            r#"{"accepted":1.5,"duplicates":0,"entry_ids":[]}"#,
            r#"{"accepted":1,"duplicates":0,"entry_ids":[1]}"#,
            r#"{"accepted":2,"duplicates":1,"entry_ids":[]}"#,
        ] {
            assert!(!ok(bad, 2), "{bad}");
        }
    }

    #[test]
    fn a_wrong_server_stops_flush_all_and_a_refusal_does_not() {
        let dirs = testutil::dirs("flush-all-errors");
        let outbox = Outbox::new(&dirs);
        for id in ["a", "b", "c"] {
            outbox
                .append(id, &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))])
                .unwrap();
        }
        // First run: the first session gets a page that is not ours; the run stops there.
        let (url, server) = canned_server(vec![("200 OK", "text/html", "<html></html>".into())]);
        let report = flush_all_waiting(&dirs, &cfg_for(&url), Duration::from_millis(10));
        assert_eq!(server.join().unwrap().len(), 1, "one request, then stop");
        assert_eq!((report.sessions_flushed, report.errors.len()), (0, 1));
        assert!(FlushStatus::load(&dirs).last_error.is_some());
        assert!(outbox.sessions().iter().all(|s| s.cursor == 0));

        // Second run: one session is refused (422), the other two still go through.
        let ok = json!({"accepted": 1, "duplicates": 0, "entry_ids": []}).to_string();
        let (url, server) = canned_server(vec![
            (
                "422 Unprocessable Entity",
                "application/json",
                r#"{"error":"validation"}"#.into(),
            ),
            ("200 OK", "application/json", ok.clone()),
            ("200 OK", "application/json", ok),
        ]);
        let report = flush_all_waiting(&dirs, &cfg_for(&url), Duration::from_millis(10));
        assert_eq!(server.join().unwrap().len(), 3);
        assert_eq!((report.sessions_flushed, report.errors.len()), (2, 1));
        assert!(report.errors[0].contains("422"));
        assert_eq!(
            outbox
                .sessions()
                .iter()
                .filter(|s| s.pending_bytes() == 0)
                .count(),
            2
        );
    }

    #[test]
    fn a_session_another_flush_holds_is_skipped_not_reported_as_down() {
        let dirs = testutil::dirs("flush-all-busy");
        let outbox = Outbox::new(&dirs);
        for id in ["a", "b", "c"] {
            outbox
                .append(id, &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))])
                .unwrap();
        }
        // Whichever session comes first is held by another flush.
        let first = outbox.sessions()[0].session_id.clone();
        let held = lock_session(&outbox, &first, Duration::from_millis(10)).expect("lock");
        let ok = json!({"accepted": 1, "duplicates": 0, "entry_ids": []}).to_string();
        let (url, server) = canned_server(vec![
            ("200 OK", "application/json", ok.clone()),
            ("200 OK", "application/json", ok),
        ]);
        let cfg = cfg_for(&url);
        let report = flush_all_waiting(&dirs, &cfg, Duration::from_millis(30));
        assert_eq!(
            server.join().unwrap().len(),
            2,
            "the other two sessions were sent"
        );
        assert_eq!(report.sessions_with_pending, 3);
        assert_eq!(report.sessions_flushed, 2);
        assert_eq!(report.sessions_busy, 1);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let st = FlushStatus::load(&dirs);
        assert!(st.last_ok_at.is_some() && st.last_error.is_none());
        assert_eq!(outbox.cursor(&first), 0);

        // The same for a single-session flush: busy is not recorded as a failed delivery.
        assert_eq!(
            flush_session(&dirs, &cfg, &first, Duration::from_millis(10)),
            Err(FlushError::Busy)
        );
        drop(held);
    }

    #[test]
    fn a_held_lock_makes_the_second_flush_wait_then_give_up() {
        let dirs = testutil::dirs("flush-lock");
        let outbox = Outbox::new(&dirs);
        outbox
            .append(
                "s1",
                &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))],
            )
            .unwrap();
        let held = lock_session(&outbox, "s1", Duration::from_millis(10)).expect("first lock");
        let started = Instant::now();
        assert!(lock_session(&outbox, "s1", Duration::from_millis(120)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(100));
        drop(held);
        assert!(lock_session(&outbox, "s1", Duration::from_millis(10)).is_some());
    }

    #[test]
    fn prune_removes_only_old_fully_sent_sessions() {
        let dirs = testutil::dirs("flush-prune");
        let outbox = Outbox::new(&dirs);
        for id in ["sent-old", "pending-old", "sent-new", "torn-old"] {
            outbox
                .append(id, &[SessionEvent::new(event_kind::COMPACT, 0, json!({}))])
                .unwrap();
        }
        let len = |id: &str| {
            std::fs::metadata(outbox.events_path(id).unwrap())
                .unwrap()
                .len()
        };
        outbox.set_cursor("sent-old", len("sent-old")).unwrap();
        outbox.set_cursor("sent-new", len("sent-new")).unwrap();
        // Everything complete was sent; a torn fragment is all that is left.
        outbox.set_cursor("torn-old", len("torn-old")).unwrap();
        {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(outbox.events_path("torn-old").unwrap())
                .unwrap()
                .write_all(b"{\"id\":\"torn")
                .unwrap();
        }
        let old = SystemTime::now() - Duration::from_secs(40 * 86_400);
        for id in ["sent-old", "pending-old", "torn-old"] {
            let f = std::fs::OpenOptions::new()
                .append(true)
                .open(outbox.events_path(id).unwrap())
                .unwrap();
            f.set_modified(old).unwrap();
        }
        assert_eq!(prune(&outbox, 30), 2);
        let left: Vec<String> = outbox
            .sessions()
            .into_iter()
            .map(|s| s.session_id)
            .collect();
        assert!(
            left.contains(&"pending-old".to_string()) && left.contains(&"sent-new".to_string())
        );
        assert!(!left.contains(&"sent-old".to_string()));
        assert!(!left.contains(&"torn-old".to_string()));
        assert_eq!(prune(&outbox, 0), 0, "0 disables pruning");
    }

    #[test]
    fn ingest_url_is_built_from_the_base() {
        assert_eq!(
            ingest_url("http://10.0.0.5:8787/", "00893aaf-19fa"),
            "http://10.0.0.5:8787/api/v1/ingest/claude-code/sessions/00893aaf-19fa/events"
        );
        assert_eq!(
            ingest_url("http://h", "a b"),
            "http://h/api/v1/ingest/claude-code/sessions/a%20b/events"
        );
    }
}
