//! Tests that run the real `kjko-workspace-hook` binary.
//!
//! Every invocation gets `KJKO_CONFIG_DIR` / `KJKO_STATE_DIR` (and `HOME`) inside a scratch
//! folder, so nothing touches the real home configuration. The scratch base is
//! `KJKO_TEST_SCRATCH` when set, else cargo's per-target temp folder.
//!
//! Network: a tiny mock of the ingest endpoint listens on a kernel-assigned loopback port
//! for the duration of a test. The real server is exercised by the end-to-end script, not
//! here.

use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------------------

struct Sandbox {
    base: PathBuf,
    project: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::var_os("KJKO_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let base = root.join(format!("cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("project")).unwrap();
        std::fs::create_dir_all(base.join("home")).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        Sandbox {
            project: base.join("project"),
            base,
        }
    }

    fn config_dir(&self) -> PathBuf {
        self.base.join("config")
    }
    fn state_dir(&self) -> PathBuf {
        self.base.join("state")
    }
    fn outbox_file(&self, session: &str) -> PathBuf {
        self.state_dir()
            .join("outbox")
            .join(format!("{session}.jsonl"))
    }

    /// The binary with a clean, sandboxed environment. The test run itself may happen
    /// inside a Claude Code session, so its session variables are removed.
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kjko-workspace-hook"));
        c.env("KJKO_CONFIG_DIR", self.config_dir())
            .env("KJKO_STATE_DIR", self.state_dir())
            .env("HOME", self.base.join("home"))
            // The sandbox lives inside this repository's target folder: git must not walk up
            // out of it and take the repository for the project.
            .env("GIT_CEILING_DIRECTORIES", &self.base)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("KJKO_TOKEN")
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .current_dir(&self.base);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd().args(args).stdin(Stdio::null()).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "kjko-workspace-hook {args:?} failed: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Pipe a hook input into `kjko-workspace-hook hook <event>`.
    fn hook_cmd(&self, mut cmd: Command, event: &str, mut input: Value) -> Output {
        if input.get("cwd").is_none() {
            input["cwd"] = json!(self.project.to_string_lossy());
        }
        input["hook_event_name"] = json!(event);
        let mut child = cmd
            .args(["hook", event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "a hook must always exit 0");
        out
    }

    fn hook(&self, event: &str, input: Value) -> Output {
        self.hook_cmd(self.cmd(), event, input)
    }

    fn events(&self, session: &str) -> Vec<Value> {
        std::fs::read_to_string(self.outbox_file(session))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).expect("every outbox line is JSON"))
            .collect()
    }

    fn cursor(&self, session: &str) -> u64 {
        std::fs::read_to_string(
            self.state_dir()
                .join("outbox")
                .join(format!("{session}.cursor")),
        )
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
    }

    fn outbox_len(&self, session: &str) -> u64 {
        std::fs::metadata(self.outbox_file(session))
            .map(|m| m.len())
            .unwrap_or(0)
    }

    fn enable(&self) {
        let out = self.ok(&["enable", self.project.to_str().unwrap()]);
        assert!(out.contains("기록을 켰습니다"), "{out}");
    }

    fn login(&self, mock: &Mock) {
        self.ok(&[
            "login",
            "--server",
            &mock.url(),
            "--token",
            "good-token",
            "--no-check",
        ]);
    }
}

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    auth: String,
    body: Value,
}

/// A minimal stand-in for the kjko-workspace server: `/api/v1/me` and the ingest endpoint, with event
/// id de-duplication like the real one. `status` chooses the response code for ingest.
struct Mock {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
    seen_ids: Arc<Mutex<HashSet<String>>>,
    status: Arc<AtomicU16>,
}

impl Mock {
    fn start() -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen_ids = Arc::new(Mutex::new(HashSet::new()));
        let status = Arc::new(AtomicU16::new(200));
        let (r, s, st) = (requests.clone(), seen_ids.clone(), status.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (r, s, st) = (r.clone(), s.clone(), st.clone());
                std::thread::spawn(move || {
                    let _ = Mock::serve(stream, &r, &s, &st);
                });
            }
        });
        Mock {
            addr,
            requests,
            seen_ids,
            status,
        }
    }

    fn serve(
        stream: TcpStream,
        requests: &Mutex<Vec<Request>>,
        seen: &Mutex<HashSet<String>>,
        status: &AtomicU16,
    ) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let (mut len, mut auth) = (0usize, String::new());
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                match k.to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap_or(0),
                    "authorization" => auth = v.trim().to_string(),
                    _ => {}
                }
            }
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body)?;
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        requests.lock().unwrap().push(Request {
            method: method.clone(),
            path: path.clone(),
            auth: auth.clone(),
            body: body.clone(),
        });
        let (code, text) = if auth != "Bearer good-token" {
            (401, json!({"error": "unauthorized"}).to_string())
        } else if path == "/api/v1/me" {
            (200, json!({"username": "owner", "tz": "UTC", "day_boundary_hour": 0, "today": "2026-12-09"}).to_string())
        } else if path.starts_with("/api/v1/ingest/claude-code/sessions/") {
            let code = status.load(Ordering::SeqCst);
            if code == 200 {
                let (mut accepted, mut duplicates) = (0, 0);
                let mut seen = seen.lock().unwrap();
                for ev in body["events"].as_array().into_iter().flatten() {
                    if seen.insert(ev["id"].as_str().unwrap_or("").to_string()) {
                        accepted += 1;
                    } else {
                        duplicates += 1;
                    }
                }
                (200, json!({"accepted": accepted, "duplicates": duplicates, "entry_ids": ["01ENTRY"]}).to_string())
            } else {
                (
                    code,
                    json!({"error": "internal", "message": "고장"}).to_string(),
                )
            }
        } else {
            (404, json!({"error": "not_found"}).to_string())
        };
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )?;
        stream.flush()
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn ingest_requests(&self) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.contains("/ingest/"))
            .cloned()
            .collect()
    }

    fn unique_events(&self) -> usize {
        self.seen_ids.lock().unwrap().len()
    }
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn edit_input(sb: &Sandbox, session: &str, file: &str) -> Value {
    json!({
        "session_id": session, "permission_mode": "default", "tool_name": "Edit",
        "tool_input": {"file_path": sb.project.join(file).to_string_lossy(), "old_string": "a", "new_string": "b"},
        "tool_response": {"filePath": sb.project.join(file).to_string_lossy()}, "tool_use_id": "toolu_x", "duration_ms": 3
    })
}

// ---------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------

#[test]
fn hooks_are_silent_and_record_only_in_enabled_projects() {
    let sb = Sandbox::new("hooks");
    // Before `enable`: nothing is recorded, nothing is printed, exit code 0.
    let out = sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "s1", "prompt": "안녕"}),
    );
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(!sb.state_dir().exists());

    sb.enable();
    assert!(
        sb.ok(&["enable", sb.project.to_str().unwrap()])
            .contains("이미 기록 중")
    );

    for (event, input) in [
        (
            "SessionStart",
            json!({"session_id": "s1", "source": "startup", "model": "claude-opus-5"}),
        ),
        (
            "UserPromptSubmit",
            json!({"session_id": "s1", "prompt": "로그인 잠금 추가, 키는 sk-abcdefghijklmnopqrstuvwxyz0123"}),
        ),
        ("PostToolUse", edit_input(&sb, "s1", "src/auth.rs")),
        (
            "PreCompact",
            json!({"session_id": "s1", "trigger": "auto", "custom_instructions": null}),
        ),
        ("SessionEnd", json!({"session_id": "s1", "reason": "other"})),
    ] {
        let out = sb.hook(event, input);
        if event == "SessionStart" {
            // The one thing a hook prints by default: a few lines of context for Claude
            // about how the journal of this project is written.
            let v: Value = serde_json::from_slice(&out.stdout)
                .expect("the SessionStart hook prints one JSON object");
            assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
            let text = v["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert!(
                text.contains("mcp__plugin_kjko-workspace-journal_journal__journal_note")
                    && text.contains("\"s1\"")
                    && text.contains("진행 내용 정리해서 적어줘"),
                "{text}"
            );
        } else {
            assert!(
                out.stdout.is_empty(),
                "{event} printed: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        assert!(
            out.stderr.is_empty(),
            "{event} stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let events = sb.events("s1");
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        vec![
            "session_start",
            "prompt",
            "file_edit",
            "compact",
            "session_end"
        ]
    );
    assert_eq!(events[0]["payload"]["project"], "project");
    assert_eq!(events[2]["payload"]["path"], "src/auth.rs");
    let raw = std::fs::read_to_string(sb.outbox_file("s1")).unwrap();
    assert!(
        !raw.contains("sk-abcdefghijklmnop"),
        "secrets are redacted before they reach the disk"
    );

    // A sibling folder is not enabled. Garbage input and an unknown event never fail.
    let out = sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "s2", "cwd": sb.base.join("home").to_string_lossy(), "prompt": "x"}),
    );
    assert!(out.stdout.is_empty());
    assert!(!sb.outbox_file("s2").exists());
    let mut child = sb
        .cmd()
        .args(["hook", "Stop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\x00\xff not json")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
    assert!(
        sb.hook("SomeFutureEvent", json!({"session_id": "s1"}))
            .stdout
            .is_empty()
    );

    // Started with no arguments (an old Claude Code that ignores `args`): the event name is
    // taken from the input and nothing but hook output is ever printed.
    let mut child = sb
        .cmd()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit", "cwd": sb.project.to_string_lossy(), "prompt": "인자 없이"});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
    assert_eq!(
        sb.events("s1").last().unwrap()["payload"]["text"],
        "인자 없이"
    );

    // `disable` stops recording.
    assert!(
        sb.ok(&["disable", sb.project.to_str().unwrap()])
            .contains("기록을 껐습니다")
    );
    let before = sb.events("s1").len();
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "s1", "prompt": "꺼진 뒤"}),
    );
    assert_eq!(sb.events("s1").len(), before);
}

#[test]
fn stop_hook_is_silent_by_default_and_asks_only_in_the_opt_in_modes() {
    let sb = Sandbox::new("stop");
    sb.enable();
    // Default: the narrative is written when the owner asks. Work was done, there is no
    // narrative, and the Stop hook still prints nothing and asks for no extra turn.
    sb.hook(
        "SessionStart",
        json!({"session_id": "n0", "source": "startup"}),
    );
    sb.hook("PostToolUse", edit_input(&sb, "n0", "a.rs"));
    let out = sb.hook("Stop", json!({"session_id": "n0", "stop_hook_active": false, "last_assistant_message": "수정했습니다."}));
    assert!(
        out.stdout.is_empty() && out.stderr.is_empty(),
        "Stop printed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(sb.events("n0").last().unwrap()["kind"], "stop");
    assert_eq!(sb.ok(&["narrative"]).trim(), "manual");
    let status: Value = serde_json::from_str(&sb.ok(&["status", "--json"])).unwrap();
    assert_eq!(status["narrative"]["mode"], "manual");
    assert_eq!(status["narrative"]["session_hint"], true);

    // auto (opt-in): the Stop hook asks Claude once.
    assert!(sb.ok(&["narrative", "auto"]).contains("auto"));
    sb.hook(
        "SessionStart",
        json!({"session_id": "n1", "source": "startup"}),
    );
    sb.hook("PostToolUse", edit_input(&sb, "n1", "a.rs"));
    let out = sb.hook("Stop", json!({"session_id": "n1", "stop_hook_active": false, "last_assistant_message": "수정했습니다."}));
    let v: Value =
        serde_json::from_slice(&out.stdout).expect("the Stop hook prints one JSON object");
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "Stop");
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        text.contains("mcp__plugin_kjko-workspace-journal_journal__journal_note")
            && text.contains("n1")
    );

    // The continuation that follows has stop_hook_active = true, and later stops are throttled.
    assert!(
        sb.hook(
            "Stop",
            json!({"session_id": "n1", "stop_hook_active": true})
        )
        .stdout
        .is_empty()
    );
    assert!(
        sb.hook(
            "Stop",
            json!({"session_id": "n1", "stop_hook_active": false})
        )
        .stdout
        .is_empty()
    );

    // nudge (opt-in): a hint for the owner instead.
    assert!(sb.ok(&["narrative", "nudge"]).contains("nudge"));
    sb.hook("PostToolUse", edit_input(&sb, "n2", "a.rs"));
    let out = sb.hook("Stop", json!({"session_id": "n2"}));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap()
            .contains("/kjko-workspace-journal:wrap")
    );
    // Back to the default, under its former name `off` as well.
    assert!(sb.ok(&["narrative", "off"]).contains("manual"));
    sb.hook("PostToolUse", edit_input(&sb, "n3", "a.rs"));
    assert!(
        sb.hook("Stop", json!({"session_id": "n3"}))
            .stdout
            .is_empty()
    );
    assert_eq!(sb.ok(&["narrative"]).trim(), "manual");
    assert!(sb.ok(&["narrative", "manual"]).contains("manual"));
    assert_eq!(sb.run(&["narrative", "sometimes"]).status.code(), Some(2));
}

#[test]
fn without_a_home_folder_nothing_is_written_into_the_working_directory() {
    let sb = Sandbox::new("nohome");
    let bare = || {
        let mut c = sb.cmd();
        c.env_remove("HOME")
            .env_remove("USERPROFILE")
            .env_remove("APPDATA")
            .env_remove("LOCALAPPDATA")
            .env_remove("KJKO_CONFIG_DIR")
            .env_remove("KJKO_STATE_DIR")
            .current_dir(&sb.project);
        c
    };
    // A command the owner types says what is wrong and changes nothing.
    let out = bare()
        .args(["enable", "."])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("KJKO_CONFIG_DIR"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A hook stays silent and succeeds.
    let out = sb.hook_cmd(
        bare(),
        "UserPromptSubmit",
        json!({"session_id": "h1", "prompt": "홈 폴더 없이"}),
    );
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    let out = sb.hook_cmd(
        bare(),
        "SessionStart",
        json!({"session_id": "h1", "source": "startup"}),
    );
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    // Only one of the two overrides: still no place for the other half.
    let out = bare()
        .env("KJKO_CONFIG_DIR", sb.config_dir())
        .args(["status"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    // Nothing appeared in the project tree or anywhere else in the sandbox.
    let left: Vec<String> = std::fs::read_dir(&sb.project)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(!sb.config_dir().exists() && !sb.state_dir().exists());
    // Help and version need no folders.
    assert!(bare().arg("--version").output().unwrap().status.success());
    assert!(bare().arg("--help").output().unwrap().status.success());
    // The XDG variables are enough on their own (Linux).
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = bare()
            .env("XDG_CONFIG_HOME", sb.base.join("xdg-config"))
            .env("XDG_STATE_HOME", sb.base.join("xdg-state"))
            .args(["enable", "."])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(
            sb.base
                .join("xdg-config/kjko-workspace/projects.json")
                .exists()
        );
    }
}

/// Answer every connection with the same response, whatever is asked.
fn fixed_server(content_type: &'static str, body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut request = vec![0u8; length];
            let _ = reader.read_exact(&mut request);
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[test]
fn a_server_that_answers_200_but_is_not_ours_is_never_trusted() {
    let sb = Sandbox::new("not-ours");
    sb.enable();
    for (content_type, body) in [
        ("text/html", "<html><body>Sign in to continue</body></html>"),
        ("application/json", r#"{"status":"ok"}"#),
    ] {
        let url = fixed_server(content_type, body);
        // login: the address is refused and nothing is saved.
        let out = sb.run(&["login", "--server", &url, "--token", "good-token"]);
        assert_eq!(out.status.code(), Some(1), "{content_type}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("응답이 아닙니다"));
        assert!(!sb.config_dir().join("config.json").exists());

        // flush: the owner logged in earlier and the address now leads somewhere else.
        assert!(
            sb.run(&[
                "login",
                "--server",
                &url,
                "--token",
                "good-token",
                "--no-check"
            ])
            .status
            .success()
        );
        sb.hook(
            "UserPromptSubmit",
            json!({"session_id": "w1", "prompt": "잃어버리면 안 되는 기록"}),
        );
        for args in [&["flush", "--all"][..], &["flush", "w1"][..]] {
            let out = sb.run(args);
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("응답이 아닙니다"),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(sb.cursor("w1"), 0, "nothing is marked as sent");
        }
        let status: Value = serde_json::from_str(&sb.ok(&["status", "--json"])).unwrap();
        assert_eq!(status["pending_sessions"], 1);
        assert!(status["last_flush"]["error"].is_string());
        std::fs::remove_file(sb.config_dir().join("config.json")).unwrap();
    }
    // With the real server everything recorded meanwhile is delivered.
    let mock = Mock::start();
    sb.login(&mock);
    assert!(sb.run(&["flush", "--all"]).status.success());
    assert_eq!(sb.cursor("w1"), sb.outbox_len("w1"));
    assert_eq!(mock.unique_events(), sb.events("w1").len());
}

#[test]
fn flush_advances_only_on_success_and_replay_is_harmless() {
    let sb = Sandbox::new("flush");
    let mock = Mock::start();
    sb.enable();
    for i in 0..5 {
        sb.hook(
            "UserPromptSubmit",
            json!({"session_id": "f1", "prompt": format!("프롬프트 {i}")}),
        );
    }
    let total = sb.events("f1").len();
    assert_eq!(total, 6, "a synthesized session_start plus five prompts");

    // Not logged in: an error, nothing lost.
    let out = sb.run(&["flush", "--all"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(sb.cursor("f1"), 0);

    sb.login(&mock);
    // Server answers 500: the cursor must not move.
    mock.status.store(500, Ordering::SeqCst);
    let out = sb.run(&["flush", "--all"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("서버 응답 500"));
    assert_eq!(sb.cursor("f1"), 0);
    assert_eq!(mock.unique_events(), 0);
    let status: Value = serde_json::from_str(&sb.ok(&["status", "--json"])).unwrap();
    assert_eq!(status["pending_sessions"], 1);
    assert!(
        status["last_flush"]["error"]
            .as_str()
            .unwrap()
            .contains("500")
    );

    // Server recovers: everything goes out in order and the cursor reaches the end.
    mock.status.store(200, Ordering::SeqCst);
    let out = sb.ok(&["flush", "--all"]);
    assert!(
        out.contains(&format!("이벤트 {total}건 (새로 저장 {total}, 중복 0)")),
        "{out}"
    );
    assert_eq!(sb.cursor("f1"), sb.outbox_len("f1"));
    assert_eq!(mock.unique_events(), total);
    let sent = mock.ingest_requests();
    let last = sent.last().unwrap();
    assert_eq!(last.method, "POST");
    assert_eq!(last.path, "/api/v1/ingest/claude-code/sessions/f1/events");
    assert_eq!(last.auth, "Bearer good-token");
    assert!(
        last.body["client_version"]
            .as_str()
            .unwrap()
            .starts_with("kjko-workspace-hook/")
    );
    let texts: Vec<&str> = last.body["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["payload"]["text"].as_str())
        .collect();
    assert_eq!(
        texts,
        vec![
            "프롬프트 0",
            "프롬프트 1",
            "프롬프트 2",
            "프롬프트 3",
            "프롬프트 4"
        ]
    );

    // Nothing new: no request at all.
    let before = mock.ingest_requests().len();
    assert!(sb.ok(&["flush"]).contains("보낼 기록이 없습니다"));
    assert_eq!(mock.ingest_requests().len(), before);

    // Replay (the cursor file is lost): the server sees only duplicates.
    std::fs::remove_file(sb.state_dir().join("outbox/f1.cursor")).unwrap();
    let out = sb.ok(&["flush", "f1"]);
    assert!(
        out.contains(&format!("전송 {total}건 (새로 저장 0, 중복 {total})")),
        "{out}"
    );
    assert_eq!(mock.unique_events(), total);

    // New events after a flush: only the new lines are sent.
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "f1", "prompt": "하나 더"}),
    );
    sb.ok(&["flush", "--session", "f1"]);
    let last = mock.ingest_requests().last().unwrap().clone();
    assert_eq!(last.body["events"].as_array().unwrap().len(), 1);
    assert_eq!(mock.unique_events(), total + 1);

    // A wrong token: 401, cursor stays.
    sb.ok(&[
        "login",
        "--server",
        &mock.url(),
        "--token",
        "bad-token",
        "--no-check",
    ]);
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "f1", "prompt": "토큰 오류 중"}),
    );
    let cursor = sb.cursor("f1");
    let out = sb.run(&["flush"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("401"));
    assert_eq!(sb.cursor("f1"), cursor);
}

#[test]
fn stop_hook_starts_a_detached_flush_that_outlives_it() {
    let sb = Sandbox::new("detached");
    let mock = Mock::start();
    sb.enable();
    sb.login(&mock);
    sb.hook(
        "SessionStart",
        json!({"session_id": "d1", "source": "startup"}),
    );
    sb.hook("PostToolUse", edit_input(&sb, "d1", "a.rs"));
    let started = Instant::now();
    let out = sb.hook(
        "Stop",
        json!({"session_id": "d1", "stop_hook_active": true, "last_assistant_message": "끝"}),
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the hook does not wait for the network"
    );
    assert!(out.stdout.is_empty());
    // The hook process is gone; the flush it started delivers the events on its own.
    wait_until(
        "the detached flush to deliver the stop event",
        Duration::from_secs(10),
        || {
            mock.ingest_requests().iter().any(|r| {
                r.body["events"]
                    .as_array()
                    .is_some_and(|evs| evs.iter().any(|e| e["kind"] == "stop"))
            })
        },
    );
    wait_until(
        "the cursor to reach the end",
        Duration::from_secs(5),
        || sb.cursor("d1") == sb.outbox_len("d1"),
    );
    assert_eq!(mock.unique_events(), sb.events("d1").len());

    // SessionEnd: appended and flushed the same way.
    sb.hook(
        "SessionEnd",
        json!({"session_id": "d1", "reason": "prompt_input_exit"}),
    );
    wait_until("the session_end event", Duration::from_secs(10), || {
        mock.unique_events() == sb.events("d1").len()
    });

    // Server down while the session goes on: events stay, and the next SessionStart of any
    // session sends what was left behind.
    mock.status.store(503, Ordering::SeqCst);
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "d2", "prompt": "서버가 꺼진 동안"}),
    );
    sb.hook(
        "Stop",
        json!({"session_id": "d2", "stop_hook_active": true}),
    );
    wait_until(
        "the failed attempt to be logged",
        Duration::from_secs(10),
        || {
            std::fs::read_to_string(sb.state_dir().join("hook.log"))
                .is_ok_and(|l| l.contains("503"))
        },
    );
    assert_eq!(sb.cursor("d2"), 0);
    mock.status.store(200, Ordering::SeqCst);
    sb.hook(
        "SessionStart",
        json!({"session_id": "d3", "source": "startup"}),
    );
    wait_until("the recovery flush", Duration::from_secs(10), || {
        sb.cursor("d2") == sb.outbox_len("d2") && sb.cursor("d3") == sb.outbox_len("d3")
    });
    assert_eq!(
        mock.unique_events(),
        sb.events("d1").len() + sb.events("d2").len() + sb.events("d3").len()
    );
}

#[test]
fn parallel_hooks_and_parallel_flushes_lose_and_duplicate_nothing() {
    let sb = Sandbox::new("parallel");
    let mock = Mock::start();
    sb.enable();
    sb.hook(
        "SessionStart",
        json!({"session_id": "p1", "source": "startup"}),
    );
    const N: usize = 24;
    let children: Vec<_> = (0..N)
        .map(|i| {
            let mut input = edit_input(&sb, "p1", &format!("src/file_{i}.rs"));
            input["cwd"] = json!(sb.project.to_string_lossy());
            input["hook_event_name"] = json!("PostToolUse");
            let mut child = sb
                .cmd()
                .args(["hook", "PostToolUse"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.to_string().as_bytes())
                .unwrap();
            child
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    let events = sb.events("p1");
    let paths: HashSet<String> = events
        .iter()
        .filter(|e| e["kind"] == "file_edit")
        .map(|e| e["payload"]["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        paths.len(),
        N,
        "every concurrent hook wrote exactly one intact line"
    );
    let ids: HashSet<&str> = events.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), events.len());

    sb.login(&mock);
    let flushes: Vec<_> = (0..4)
        .map(|_| {
            sb.cmd()
                .args(["flush", "--all"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for f in flushes {
        let out = f.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(mock.unique_events(), events.len());
    assert_eq!(sb.cursor("p1"), sb.outbox_len("p1"));
    // The lock serialises the flushes, so the events were sent exactly once.
    let sent: usize = mock
        .ingest_requests()
        .iter()
        .map(|r| r.body["events"].as_array().map_or(0, Vec::len))
        .sum();
    assert_eq!(sent, events.len());
}

#[test]
fn mcp_server_over_process_stdio() {
    let sb = Sandbox::new("mcp");
    sb.enable();
    sb.hook(
        "SessionStart",
        json!({"session_id": "m1", "source": "startup"}),
    );
    let mut child = sb
        .cmd()
        .arg("mcp")
        .env("CLAUDE_PROJECT_DIR", &sb.project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |msg: Value| -> Value {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let init = call(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let tools = call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}));
    assert_eq!(tools["result"]["tools"][0]["name"], "journal_note");
    // No session_id argument and no environment id: the most recent session of the project.
    let res = call(
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "journal_note", "arguments": {
            "summary": "MCP로 남긴 서술", "done": ["하나"], "decisions": [{"choice": "A", "reason": "B"}], "remaining": [], "tags": ["테스트"]
        }}}),
    );
    assert_eq!(res["result"]["isError"], false, "{res}");
    drop(call);
    drop(stdin);
    assert!(
        child.wait().unwrap().success(),
        "the server exits when stdin closes"
    );

    let last = sb.events("m1").last().unwrap().clone();
    assert_eq!(last["kind"], "narrative");
    assert_eq!(last["payload"]["summary"], "MCP로 남긴 서술");
    assert_eq!(last["payload"]["decisions"][0]["reason"], "B");
    assert_eq!(last["payload"]["tests_note"], Value::Null);
}

#[test]
fn login_status_render_pause_and_permissions() {
    let sb = Sandbox::new("misc");
    let mock = Mock::start();
    // Missing arguments.
    assert_eq!(sb.run(&["login"]).status.code(), Some(2));
    assert_eq!(
        sb.run(&["login", "--server", &mock.url()]).status.code(),
        Some(2)
    );
    // A rejected token is not saved.
    let out = sb.run(&["login", "--server", &mock.url(), "--token", "bad-token"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!sb.config_dir().join("config.json").exists());
    // A good token is checked against /api/v1/me and the owner's time zone is remembered.
    let out = sb.ok(&[
        "login",
        "--server",
        &format!("{}/", mock.url()),
        "--token",
        "good-token",
    ]);
    assert!(out.contains("서버 확인 완료 (계정 owner)"), "{out}");
    let cfg: Value =
        serde_json::from_slice(&std::fs::read(sb.config_dir().join("config.json")).unwrap())
            .unwrap();
    assert_eq!(cfg["server"], mock.url());
    assert_eq!(cfg["token"], "good-token");
    assert_eq!(cfg["tz"], "UTC");
    assert_eq!(cfg["day_boundary_hour"], 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(sb.config_dir().join("config.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "the token file is readable by the owner only");
        let dir_mode = std::fs::metadata(sb.config_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
    // An unreachable server: saved with a warning (the outbox will deliver later).
    let out = sb.ok(&["login", "--server", "127.0.0.1:9", "--token", "good-token"]);
    assert!(out.contains("확인은 건너뛰었습니다"), "{out}");
    sb.login(&mock);

    // status (text and JSON), from inside and outside the project.
    sb.enable();
    let text = String::from_utf8(
        sb.cmd()
            .arg("status")
            .current_dir(&sb.project)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(text.contains("기록함 (프로젝트 project)"), "{text}");
    assert!(!text.contains("good-token"), "the token is masked");
    let outside: Value = serde_json::from_str(&sb.ok(&["status", "--json"])).unwrap();
    assert_eq!(outside["cwd_enabled"], false);
    assert_eq!(outside["projects"][0]["name"], "project");
    assert_eq!(outside["token_set"], true);

    // pause / resume by explicit id and by the environment variable Claude Code sets.
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "x1", "prompt": "기록됨"}),
    );
    assert!(sb.ok(&["pause", "--session", "x1"]).contains("중지"));
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "x1", "prompt": "기록 안 됨"}),
    );
    let out = sb
        .cmd()
        .arg("resume")
        .env("CLAUDE_CODE_SESSION_ID", "x1")
        .output()
        .unwrap();
    assert!(out.status.success());
    sb.hook(
        "UserPromptSubmit",
        json!({"session_id": "x1", "prompt": "다시 기록됨"}),
    );
    let texts: Vec<String> = sb
        .events("x1")
        .iter()
        .filter_map(|e| e["payload"]["text"].as_str().map(String::from))
        .collect();
    assert_eq!(texts, vec!["기록됨", "다시 기록됨"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode(sb.outbox_file("x1")),
            0o600,
            "recorded prompts are readable by the owner only"
        );
        assert_eq!(mode(sb.state_dir().join("outbox")), 0o700);
    }
    assert_eq!(
        sb.run(&["pause"]).status.code(),
        Some(2),
        "no session id available"
    );

    // render works from the local outbox with the server unreachable.
    mock.status.store(500, Ordering::SeqCst);
    let md = sb.ok(&["render", "--today"]);
    assert!(md.contains("업무일지 (로컬 보관함)"), "{md}");
    // Titled after the first prompt that names something ("기록됨" alone is too short to).
    assert!(md.contains("· project · 다시 기록됨"), "{md}");
    assert!(
        sb.ok(&["render", "--date", "2020-01-01"])
            .contains("세션이 없습니다")
    );
    assert_eq!(sb.run(&["render", "--date", "어제"]).status.code(), Some(2));

    // Help and unknown commands.
    assert!(sb.ok(&["--help"]).contains("kjko-workspace-hook enable"));
    assert!(sb.ok(&["--version"]).starts_with("kjko-workspace-hook "));
    assert_eq!(sb.run(&["frobnicate"]).status.code(), Some(2));
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=workspace test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn git_facts_with_git_and_silent_degradation_without() {
    let sb = Sandbox::new("git");
    if git_available() {
        git(&sb.project, &["init", "-q", "-b", "main"]);
        std::fs::write(sb.project.join("README.md"), "hello\n").unwrap();
        git(&sb.project, &["add", "."]);
        git(&sb.project, &["commit", "-q", "-m", "init"]);
        git(&sb.project, &["checkout", "-q", "-b", "feat/login"]);
        // Dirty before the session starts: must not be reported as this session's change.
        std::fs::write(sb.project.join("already-dirty.txt"), "x\n").unwrap();
    } else {
        // No git on this machine: a hand-made .git is enough for the file-based reader.
        let g = sb.project.join(".git");
        std::fs::create_dir_all(g.join("refs/heads/feat")).unwrap();
        std::fs::write(g.join("HEAD"), "ref: refs/heads/feat/login\n").unwrap();
        std::fs::write(
            g.join("refs/heads/feat/login"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
    }
    // `enable` from a sub-folder picks the git root.
    std::fs::create_dir_all(sb.project.join("src")).unwrap();
    let out = sb.ok(&["enable", sb.project.join("src").to_str().unwrap()]);
    assert!(
        out.contains(&format!("{} (git 저장소)", sb.project.display())),
        "{out}"
    );

    sb.hook(
        "SessionStart",
        json!({"session_id": "g1", "source": "startup"}),
    );
    let start = sb.events("g1")[0].clone();
    assert_eq!(start["payload"]["git_root_name"], "project");
    assert_eq!(start["payload"]["branch"], "feat/login");
    let start_sha = start["payload"]["head_sha"].as_str().unwrap().to_string();
    assert_eq!(start_sha.len(), 10);

    if git_available() {
        std::fs::write(sb.project.join("src/new.rs"), "fn main() {}\n").unwrap();
        std::fs::write(sb.project.join("README.md"), "hello\nworld\n").unwrap();
        git(&sb.project, &["add", "README.md"]);
        git(&sb.project, &["commit", "-q", "-m", "docs: 설명 추가"]);
        sb.hook("Stop", json!({"session_id": "g1", "stop_hook_active": true, "last_assistant_message": "커밋했습니다."}));
        let stop = sb.events("g1").last().unwrap().clone();
        assert_eq!(stop["kind"], "stop");
        let status: Vec<(String, String)> = stop["payload"]["git_status"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                (
                    g["status"].as_str().unwrap().to_string(),
                    g["path"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            status,
            vec![("?".to_string(), "src/".to_string())],
            "the new untracked folder, but not the file that was dirty at the start"
        );
        let commits = stop["payload"]["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["subject"], "docs: 설명 추가");
        let head = stop["payload"]["head_sha"].as_str().unwrap();
        assert_ne!(head, start_sha);
        assert_eq!(commits[0]["sha"], head);
    }

    // Without a git binary on PATH the Stop hook still records, with what the files tell.
    let empty = sb.base.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let mut cmd = sb.cmd();
    cmd.env("PATH", &empty);
    let started = Instant::now();
    let out = sb.hook_cmd(
        cmd,
        "Stop",
        json!({"session_id": "g1", "stop_hook_active": true, "last_assistant_message": "git 없이"}),
    );
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(started.elapsed() < Duration::from_secs(2));
    let stop = sb.events("g1").last().unwrap().clone();
    assert_eq!(stop["payload"]["last_assistant_message"], "git 없이");
    assert_eq!(stop["payload"]["git_status"], json!([]));
    assert_eq!(stop["payload"]["commits"], json!([]));
    assert_eq!(
        stop["payload"]["head_sha"].as_str().unwrap().len(),
        10,
        "HEAD is read from the .git files"
    );
}

#[test]
fn note_is_sent_or_queued() {
    let sb = Sandbox::new("note");
    let mock = Mock::start();
    sb.enable();
    sb.login(&mock);
    // The mock has no /items route (404): the note is queued, not lost.
    let out = sb.ok(&["note", "배포", "전에", "마이그레이션", "확인"]);
    assert!(out.contains("로컬에 보관했습니다"), "{out}");
    let status: Value = serde_json::from_str(&sb.ok(&["status", "--json"])).unwrap();
    assert_eq!(status["pending_notes"], 1);
    let req = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.path == "/api/v1/items")
        .cloned()
        .unwrap();
    assert_eq!(req.body["kind"], "entry");
    assert_eq!(req.body["body_md"], "배포 전에 마이그레이션 확인");
    assert_eq!(req.body["source"], "manual");
    assert_eq!(sb.run(&["note"]).status.code(), Some(2));
    // From stdin, as the note skill does.
    let mut child = sb
        .cmd()
        .args(["note", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("첫 줄 제목\n둘째 줄 \"따옴표\" 포함\n".as_bytes())
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    let req = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .rfind(|r| r.path == "/api/v1/items")
        .cloned()
        .unwrap();
    assert_eq!(req.body["title"], "첫 줄 제목");
    let mut buf = String::new();
    std::fs::File::open(sb.state_dir().join("notes-pending.jsonl"))
        .unwrap()
        .read_to_string(&mut buf)
        .unwrap();
    assert_eq!(buf.lines().count(), 2);
}
