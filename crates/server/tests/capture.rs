//! Integration tests for binary-free capture: the raw hook route, the capture policy, the
//! MCP endpoint, the transcript import and write-ups for finished sessions.
//!
//! Every fixture here is synthetic. The transcript lines have the structure Claude Code
//! 2.1.335 writes, with made-up content.

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::OnceLock;
use tower::ServiceExt;
use workspace_core::time::{fmt_ts, now_ms};
use workspace_server::auth;
use workspace_server::config::Config;
use workspace_server::db::Db;
use workspace_server::router::{AppState, build_app};

const HOST: &str = "workspace.test:8787";
const USER: &str = "tester";
const PASSWORD: &str = "correct horse 배터리";
const HOOK: &str = "/api/v1/ingest/claude-code/hook";
const IMPORT: &str = "/api/v1/ingest/claude-code/transcript";
const SECRET: &str = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGhIjKlMnOpQrStUvWxYz";

struct TestApp {
    app: Router,
    state: AppState,
    cookie: String,
    token: String,
    _dir: tempfile::TempDir,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
    text: String,
}

impl Reply {
    fn capture(&self) -> &str {
        self.headers.get("x-worktrail-capture").and_then(|v| v.to_str().ok()).unwrap_or("")
    }
}

fn password_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| auth::hash_password(PASSWORD).unwrap())
}

impl TestApp {
    async fn new() -> TestApp {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        let db = Db::open(&cfg.db_path()).await.unwrap();
        sqlx::query("INSERT INTO user (id, username, password_hash, updated_at) VALUES (1, ?1, ?2, '2026-01-01T00:00:00.000Z')")
            .bind(USER)
            .bind(password_hash())
            .execute(&db.w)
            .await
            .unwrap();
        let token = auth::create_token(&db, "test").await.unwrap();
        let state = AppState::new(cfg, db);
        let app = build_app(state.clone());
        let mut t = TestApp {
            app,
            state,
            cookie: String::new(),
            token,
            _dir: dir,
        };
        let login = t
            .raw(
                Method::POST,
                "/api/v1/auth/login",
                &[("content-type", "application/json")],
                json!({"username": USER, "password": PASSWORD}).to_string().into_bytes(),
            )
            .await;
        assert_eq!(login.status, StatusCode::OK, "{}", login.text);
        let set_cookie = login.headers.get("set-cookie").unwrap().to_str().unwrap().to_string();
        t.cookie = set_cookie.split(';').next().unwrap().to_string();
        t
    }

    fn bearer(&self) -> String {
        format!("Bearer {}", self.token)
    }

    async fn raw(&self, method: Method, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> Reply {
        let mut req = Request::builder().method(method).uri(path).header("host", HOST);
        for (k, v) in headers {
            // As bytes: curl sends a folder name in Korean as raw UTF-8.
            req = req.header(*k, axum::http::HeaderValue::from_bytes(v.as_bytes()).unwrap());
        }
        let resp = self.app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Reply {
            status,
            headers,
            body,
            text,
        }
    }

    /// As the owner in the browser.
    async fn ui(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let origin = format!("http://{HOST}");
        let headers = [
            ("cookie", self.cookie.as_str()),
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
        ];
        self.raw(method, path, &headers, body.map(|b| b.to_string().into_bytes()).unwrap_or_default())
            .await
    }

    /// As the plugin's curl hook: the hook input as the body, the project folder in a header.
    async fn hook_from(&self, project_dir: &str, input: &Value) -> Reply {
        let bearer = self.bearer();
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
            ("x-worktrail-project-dir", project_dir),
        ];
        // Hooks never arrive in the same millisecond; keep the stored order that of the calls.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        self.raw(Method::POST, HOOK, &headers, input.to_string().into_bytes()).await
    }

    async fn hook(&self, input: &Value) -> Reply {
        self.hook_from("/home/u/work/shop-api", input).await
    }

    async fn mcp_with(&self, headers: &[(&str, &str)], msg: &Value) -> Reply {
        let bearer = self.bearer();
        let mut all = vec![
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
        ];
        all.extend_from_slice(headers);
        self.raw(Method::POST, "/mcp", &all, msg.to_string().into_bytes()).await
    }

    async fn mcp(&self, msg: Value) -> Reply {
        self.mcp_with(&[], &msg).await
    }

    /// `tools/call`: the result text and whether it is an error result.
    async fn tool(&self, name: &str, args: Value) -> (String, bool) {
        let r = self
            .mcp(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}}))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        assert_eq!(r.body["id"], 7);
        let result = &r.body["result"];
        (
            result["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{}", r.text))
                .to_string(),
            result["isError"].as_bool().unwrap(),
        )
    }

    async fn import_as(&self, authorization: &str, query: &str, body: Vec<u8>) -> Reply {
        let path = if query.is_empty() {
            IMPORT.to_string()
        } else {
            format!("{IMPORT}?{query}")
        };
        self.raw(Method::POST, &path, &[("authorization", authorization)], body).await
    }

    async fn import(&self, query: &str, lines: &[String]) -> Reply {
        let r = self.import_as(&self.bearer(), query, lines.join("\n").into_bytes()).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        r
    }

    /// The journal entries of a session, by day, each with its facts.
    async fn entries(&self, session: &str) -> Vec<Value> {
        let list = self.ui(Method::GET, "/api/v1/items?kind=entry", None).await;
        assert_eq!(list.status, StatusCode::OK, "{}", list.text);
        let mut out = Vec::new();
        for item in list.body["items"].as_array().unwrap() {
            if item["source_ref"].as_str().is_some_and(|r| r.starts_with(&format!("{session}#"))) {
                let id = item["id"].as_str().unwrap();
                out.push(self.ui(Method::GET, &format!("/api/v1/items/{id}"), None).await.body["item"].clone());
            }
        }
        out.sort_by_key(|e| e["local_date"].as_str().unwrap_or("").to_string());
        out
    }

    async fn event_count(&self, session: &str) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM session_event WHERE session_id = ?1")
            .bind(session)
            .fetch_one(&self.state.db.r)
            .await
            .unwrap()
    }

    async fn kinds(&self, session: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT kind FROM session_event WHERE session_id = ?1 ORDER BY ts, id")
            .bind(session)
            .fetch_all(&self.state.db.r)
            .await
            .unwrap()
    }

    /// Everything stored anywhere as text, to prove a secret is nowhere.
    async fn everything_stored(&self) -> String {
        let events: Vec<String> = sqlx::query_scalar("SELECT payload FROM session_event")
            .fetch_all(&self.state.db.r)
            .await
            .unwrap();
        let items: Vec<String> = sqlx::query_scalar("SELECT title || ' ' || body_md || ' ' || COALESCE(facts, '') FROM item")
            .fetch_all(&self.state.db.r)
            .await
            .unwrap();
        format!("{} {}", events.join(" "), items.join(" "))
    }
}

// ---------------------------------------------------------------------------------------
// Hook input samples (the shapes the hooks reference documents)
// ---------------------------------------------------------------------------------------

fn hook_input(session: &str, event: &str, extra: Value) -> Value {
    let mut v = json!({
        "session_id": session,
        "transcript_path": format!("/home/u/.claude/projects/-home-u-work-shop-api/{session}.jsonl"),
        "cwd": "/home/u/work/shop-api",
        "permission_mode": "default",
        "hook_event_name": event,
    });
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    v
}

/// One whole session as the hooks would report it, in order.
fn live_session(session: &str) -> Vec<Value> {
    let bash_ok = |stdout: &str| json!({"stdout": stdout, "stderr": "", "interrupted": false, "isImage": false});
    vec![
        hook_input(session, "SessionStart", json!({"source": "startup", "model": "claude-sonnet-4-6"})),
        hook_input(
            session,
            "UserPromptSubmit",
            json!({"prompt_id": format!("{session}-p1"), "prompt": "로그인 5회 실패 시 잠금 처리 추가해줘"}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"prompt_id": format!("{session}-p1"), "tool_name": "Edit", "tool_use_id": format!("toolu_{session}_edit"),
                   "tool_input": {"file_path": "/home/u/work/shop-api/src/auth.rs", "old_string": "fn a() {}", "new_string": "fn b() {}"},
                   "tool_response": {"filePath": "/home/u/work/shop-api/src/auth.rs", "success": true}}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"tool_name": "Write", "tool_use_id": format!("toolu_{session}_write"),
                   "tool_input": {"file_path": "tests/lock.rs", "content": "// 새 테스트"},
                   "tool_response": {"type": "create", "filePath": "/home/u/work/shop-api/tests/lock.rs"}}),
        ),
        hook_input(
            session,
            "PostToolUseFailure",
            json!({"tool_name": "Bash", "tool_use_id": format!("toolu_{session}_fail"), "is_interrupt": false,
                   "tool_input": {"command": "cargo test auth", "description": "인증 테스트"},
                   "error": "Exit code 101\nrunning 4 tests\ntest result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured"}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"tool_name": "Bash", "tool_use_id": format!("toolu_{session}_pass"),
                   "tool_input": {"command": "cargo test auth", "description": "인증 테스트"},
                   "tool_response": bash_ok("running 4 tests\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured")}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"tool_name": "Bash", "tool_use_id": format!("toolu_{session}_commit"),
                   "tool_input": {"command": "git commit -am 'feat: 로그인 잠금'"},
                   "tool_response": bash_ok("[feat/login 1a2b3c4] feat: 로그인 잠금\n 2 files changed, 30 insertions(+)")}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"tool_name": "PowerShell", "tool_use_id": format!("toolu_{session}_ps"),
                   "tool_input": {"command": "Get-ChildItem src"}, "tool_response": bash_ok("auth.rs")}),
        ),
        hook_input(
            session,
            "PostToolUse",
            json!({"tool_name": "NotebookEdit", "tool_use_id": format!("toolu_{session}_nb"),
                   "tool_input": {"notebook_path": "/home/u/work/shop-api/notes/analysis.ipynb", "new_source": "x"}, "tool_response": {}}),
        ),
        hook_input(session, "PreCompact", json!({"trigger": "auto", "custom_instructions": ""})),
        hook_input(
            session,
            "Stop",
            json!({"prompt_id": format!("{session}-p1"), "stop_hook_active": false, "last_assistant_message": "handle_login 에 잠금 처리를 넣었습니다."}),
        ),
        hook_input(session, "SessionEnd", json!({"reason": "prompt_input_exit"})),
    ]
}

// ---------------------------------------------------------------------------------------
// Raw hook ingest
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn raw_hook_maps_every_forwarded_event_and_answers_with_hook_output() {
    let t = TestApp::new().await;
    for input in live_session("live-1") {
        let r = t.hook(&input).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        assert_eq!(r.capture(), "recorded", "{input}");
        if input["hook_event_name"] == "SessionStart" {
            // Valid SessionStart hook output that hands Claude the session id.
            assert_eq!(r.body["hookSpecificOutput"]["hookEventName"], "SessionStart");
            let hint = r.body["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(hint.contains("\"live-1\""), "{hint}");
            assert!(hint.contains("mcp__plugin_worktrail-journal_journal__journal_note"), "{hint}");
            assert!(hint.contains("요청할 때만"), "{hint}");
        } else {
            // Nothing on stdout for the other events.
            assert!(r.text.is_empty(), "{} -> {}", input["hook_event_name"], r.text);
        }
    }
    assert_eq!(
        t.kinds("live-1").await,
        vec![
            "session_start",
            "prompt",
            "file_edit",
            "file_edit",
            "bash_failed",
            "bash",
            "bash",
            "bash",
            "file_edit",
            "compact",
            "stop",
            "session_end"
        ]
    );

    let entries = t.entries("live-1").await;
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e["source"], "claude_code");
    assert_eq!(e["project"], "shop-api");
    assert_eq!(e["status"], "final");
    let f = &e["facts"];
    assert_eq!(f["origin"], "live");
    assert_eq!(f["end_reason"], "prompt_input_exit");
    assert_eq!(f["prompts"][0]["text"], "로그인 5회 실패 시 잠금 처리 추가해줘");
    let files: Vec<&str> = f["files"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap()).collect();
    assert_eq!(files, vec!["src/auth.rs", "tests/lock.rs", "notes/analysis.ipynb"]);
    let commands: Vec<(&str, &str)> = f["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["cmd"].as_str().unwrap(), c["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        commands,
        vec![
            ("cargo test auth", "failed"),
            ("cargo test auth", "ok"),
            ("git commit -am 'feat: 로그인 잠금'", "ok"),
            ("Get-ChildItem src", "ok"),
        ]
    );
    let tests: Vec<&str> = f["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["status"].as_str().unwrap())
        .collect();
    assert_eq!(tests, vec!["failed", "passed"]);
    // Git facts the route can derive: the branch and commit a committing command printed.
    assert_eq!(f["git"]["branch"], "feat/login");
    assert_eq!(f["git"]["commits"], json!([{"sha": "1a2b3c4", "subject": "feat: 로그인 잠금"}]));
    assert_eq!(f["git"]["end_sha"], "1a2b3c4");
    // What it cannot know.
    assert_eq!(f["git"]["start_sha"], Value::Null);
    assert_eq!(f["git"]["root_name"], Value::Null);
    assert!(e["body_md"].as_str().unwrap().contains("handle_login 에 잠금 처리를 넣었습니다."));
    // Neither file contents nor edit strings are stored.
    let stored = t.everything_stored().await;
    assert!(!stored.contains("fn b() {}") && !stored.contains("새 테스트"), "{stored}");
}

#[tokio::test]
async fn replaying_every_hook_request_stores_nothing_twice() {
    let t = TestApp::new().await;
    let inputs = live_session("live-2");
    for input in &inputs {
        assert_eq!(t.hook(input).await.capture(), "recorded");
    }
    let count = t.event_count("live-2").await;
    let before = t.entries("live-2").await;
    for input in &inputs {
        let r = t.hook(input).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.capture(), "duplicate", "{input}");
        // A repeated SessionStart still gets its hint.
        assert_eq!(r.text.is_empty(), input["hook_event_name"] != "SessionStart");
    }
    assert_eq!(t.event_count("live-2").await, count);
    let after = t.entries("live-2").await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["facts"], before[0]["facts"]);
    assert_eq!(after[0]["updated_at"], before[0]["updated_at"]);
}

#[tokio::test]
async fn events_without_ids_of_their_own_are_still_idempotent() {
    let t = TestApp::new().await;
    // An older Claude Code: no prompt_id, no tool_use_id.
    let prompt = hook_input("old-1", "UserPromptSubmit", json!({"prompt": "계속"}));
    let tool = hook_input(
        "old-1",
        "PostToolUse",
        json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_response": {"stdout": "a"}}),
    );
    for input in [&prompt, &tool] {
        assert_eq!(t.hook(input).await.capture(), "recorded");
        assert_eq!(t.hook(input).await.capture(), "duplicate");
    }
    // A big Write (the whole file content is in the hook input) is taken and not stored.
    let big = hook_input(
        "old-1",
        "PostToolUse",
        json!({"tool_name": "Write", "tool_use_id": "toolu_big", "tool_input": {"file_path": "big.txt", "content": "가".repeat(4 * 1024 * 1024)}}),
    );
    assert!(big.to_string().len() > 8 * 1024 * 1024);
    assert_eq!(t.hook(&big).await.capture(), "recorded");
    let largest: i64 = sqlx::query_scalar("SELECT MAX(LENGTH(payload)) FROM session_event")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert!(largest < 1000, "{largest}");
    sqlx::query("DELETE FROM session_event WHERE id IN (SELECT id FROM session_event WHERE payload LIKE '%big.txt%')")
        .execute(&t.state.db.w)
        .await
        .unwrap();
    // The first event seen was not a SessionStart: the session is opened anyway.
    assert_eq!(t.kinds("old-1").await, vec!["session_start", "prompt", "bash"]);
    let start: String = sqlx::query_scalar("SELECT payload FROM session_event WHERE session_id = 'old-1' AND kind = 'session_start'")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert!(start.contains("mid_session"), "{start}");
    // The same words in another session are another event.
    let other = hook_input("old-2", "UserPromptSubmit", json!({"prompt": "계속"}));
    assert_eq!(t.hook(&other).await.capture(), "recorded");
}

#[tokio::test]
async fn hook_events_of_a_renamed_project_land_on_its_new_name() {
    let t = TestApp::new().await;
    for input in live_session("ren-1") {
        t.hook(&input).await;
    }
    assert_eq!(t.entries("ren-1").await[0]["project"], "shop-api");
    let r = t
        .ui(Method::POST, "/api/v1/projects/shop-api/rename", Some(json!({"to": "가게 API"})))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["project"]["capture_state"], "on");
    assert_eq!(r.body["project"]["root"], "/home/u/work/shop-api");

    // The session that was running, and a new one started in the same folder.
    let more = hook_input(
        "ren-1",
        "UserPromptSubmit",
        json!({"prompt_id": "ren-1-p9", "prompt": "잠금 해제 API 도 만들어줘"}),
    );
    assert_eq!(t.hook(&more).await.capture(), "recorded");
    let r = t.hook(&hook_input("ren-2", "SessionStart", json!({"source": "startup"}))).await;
    assert_eq!(r.capture(), "recorded");
    assert_eq!(t.entries("ren-1").await[0]["project"], "가게 API");
    assert_eq!(t.entries("ren-2").await[0]["project"], "가게 API");
    // The owner's switch is the new name's: off stops the old folder too.
    let off = t
        .ui(
            Method::PUT,
            "/api/v1/capture/projects/%EA%B0%80%EA%B2%8C%20API",
            Some(json!({"state": "off"})),
        )
        .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.text);
    let r = t.hook(&hook_input("ren-3", "SessionStart", json!({"source": "startup"}))).await;
    assert_eq!(r.capture(), "off");
    let capture = t.ui(Method::GET, "/api/v1/capture", None).await;
    let names: Vec<&str> = capture.body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["가게 API"]);
}

#[tokio::test]
async fn project_comes_from_the_start_folder_and_survives_cd() {
    let t = TestApp::new().await;
    // No header (or an unexpanded variable): the `cwd` of the hook input names the project.
    let bearer = t.bearer();
    let no_header = [("authorization", bearer.as_str())];
    let mut input = hook_input("p-1", "SessionStart", json!({"source": "startup"}));
    input["cwd"] = json!("/srv/한글 폴더/backend");
    let r = t.raw(Method::POST, HOOK, &no_header, input.to_string().into_bytes()).await;
    assert_eq!(r.capture(), "recorded");
    assert_eq!(t.entries("p-1").await[0]["project"], "backend");

    let r = t
        .hook_from(
            "${CLAUDE_PROJECT_DIR}",
            &hook_input("p-2", "SessionStart", json!({"source": "startup"})),
        )
        .await;
    assert_eq!(r.capture(), "recorded");
    assert_eq!(t.entries("p-2").await[0]["project"], "shop-api");

    // A worktree Claude Code made belongs to the repository; a Windows path works as text.
    let r = t
        .hook_from(
            "C:\\work\\Shop-Web\\.claude\\worktrees\\fix-1",
            &hook_input("p-3", "SessionStart", json!({"source": "startup"})),
        )
        .await;
    assert_eq!(r.capture(), "recorded");
    let mut edit = hook_input(
        "p-3",
        "PostToolUse",
        json!({"tool_name": "Edit", "tool_use_id": "toolu_p3", "tool_input": {"file_path": "C:\\work\\Shop-Web\\src\\App.tsx"}}),
    );
    // Claude changed directory: later events report another cwd and another project folder.
    edit["cwd"] = json!("C:\\Users\\kim\\elsewhere");
    assert_eq!(t.hook_from("C:\\Users\\kim\\elsewhere", &edit).await.capture(), "recorded");
    let e = &t.entries("p-3").await[0];
    assert_eq!(e["project"], "Shop-Web");
    assert_eq!(e["facts"]["files"][0]["path"], "src/App.tsx");
}

#[tokio::test]
async fn raw_hook_ignores_what_it_cannot_use_and_needs_a_token() {
    let t = TestApp::new().await;
    // Events the plugin does not forward, and input without a session id: 200, no body.
    for input in [
        hook_input("x-1", "PreToolUse", json!({"tool_name": "Bash"})),
        hook_input("x-1", "Notification", json!({})),
        json!({"hook_event_name": "Stop"}),
        json!({"session_id": "has#hash", "hook_event_name": "Stop"}),
        json!({}),
        json!([1, 2]),
    ] {
        let r = t.hook(&input).await;
        assert_eq!(r.status, StatusCode::OK, "{input}");
        assert_eq!(r.capture(), "ignored");
        assert!(r.text.is_empty());
    }
    assert_eq!(t.event_count("x-1").await, 0);

    let bearer = t.bearer();
    let bad = t
        .raw(Method::POST, HOOK, &[("authorization", bearer.as_str())], b"{not json".to_vec())
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.body["error"], "bad_request");

    let input = hook_input("x-2", "SessionStart", json!({"source": "startup"}))
        .to_string()
        .into_bytes();
    let anon = t.raw(Method::POST, HOOK, &[], input.clone()).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
    let wrong = t
        .raw(Method::POST, HOOK, &[("authorization", "Bearer wt_wrong")], input.clone())
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    // A browser session cannot be made to post hook input from another site.
    let cross = t
        .raw(
            Method::POST,
            HOOK,
            &[("cookie", t.cookie.as_str()), ("origin", "https://evil.example")],
            input.clone(),
        )
        .await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    assert_eq!(t.event_count("x-2").await, 0);

    // A server address typed with a trailing slash gives a doubled slash in the path.
    let doubled = t
        .raw(
            Method::POST,
            "//api/v1/ingest/claude-code/hook",
            &[("authorization", bearer.as_str())],
            input,
        )
        .await;
    assert_eq!(doubled.status, StatusCode::OK, "{}", doubled.text);
    assert_eq!(doubled.capture(), "recorded");
}

#[tokio::test]
async fn secrets_in_hook_input_are_redacted_before_storing() {
    let t = TestApp::new().await;
    t.hook(&hook_input(
        "sec-1",
        "UserPromptSubmit",
        json!({"prompt_id": "sp1", "prompt": format!("이 키로 호출해줘 {SECRET}")}),
    ))
    .await;
    t.hook(&hook_input(
        "sec-1",
        "PostToolUse",
        json!({"tool_name": "Bash", "tool_use_id": "toolu_sec", "tool_input": {"command": format!("curl -H 'x-api-key: {SECRET}' https://api.example.com")},
               "tool_response": {"stdout": format!("key={SECRET}"), "stderr": ""}}),
    ))
    .await;
    t.hook(&hook_input(
        "sec-1",
        "Stop",
        json!({"last_assistant_message": format!("{SECRET} 로 호출했습니다.")}),
    ))
    .await;
    assert_eq!(t.event_count("sec-1").await, 4);
    let stored = t.everything_stored().await;
    assert!(!stored.contains("AbCdEfGhIjKl"), "{stored}");
    assert!(stored.contains("호출했습니다"));
}

// ---------------------------------------------------------------------------------------
// Capture policy
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn capture_policy_all_records_everything_but_projects_switched_off() {
    let t = TestApp::new().await;
    let empty = t.ui(Method::GET, "/api/v1/capture", None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.body, json!({"policy": "all", "projects": []}));

    for input in live_session("pol-1") {
        t.hook(&input).await;
    }
    let seen = t.ui(Method::GET, "/api/v1/capture", None).await.body;
    assert_eq!(seen["projects"].as_array().unwrap().len(), 1);
    let p = &seen["projects"][0];
    assert_eq!(
        (p["name"].as_str(), p["state"].as_str(), p["sessions"].as_i64()),
        (Some("shop-api"), Some("on"), Some(1))
    );
    assert_eq!(p["dir"], "/home/u/work/shop-api");
    assert!(p["last_event_at"].is_string());

    // Off: nothing more is recorded, and Claude is told not to write a note.
    let off = t
        .ui(Method::PUT, "/api/v1/capture/projects/shop-api", Some(json!({"state": "off"})))
        .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.text);
    assert_eq!(off.body["state"], "off");
    let before = t.event_count("pol-1").await;
    for input in live_session("pol-2") {
        let r = t.hook(&input).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.capture(), "off");
        if input["hook_event_name"] == "SessionStart" {
            let hint = r.body["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(hint.contains("꺼져") && hint.contains("호출하지 마세요"), "{hint}");
        } else {
            assert!(r.text.is_empty());
        }
    }
    // Also for the session that was being recorded.
    let late = t
        .hook(&hook_input(
            "pol-1",
            "UserPromptSubmit",
            json!({"prompt_id": "late", "prompt": "꺼진 뒤"}),
        ))
        .await;
    assert_eq!(late.capture(), "off");
    assert_eq!(t.event_count("pol-2").await, 0);
    assert_eq!(t.event_count("pol-1").await, before);
    assert!(t.entries("pol-2").await.is_empty());
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM capture_session")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(total, 1);
    // Another project is not affected.
    let other = t
        .hook_from(
            "/home/u/work/blog",
            &hook_input("pol-3", "SessionStart", json!({"source": "startup"})),
        )
        .await;
    assert_eq!(other.capture(), "recorded");

    // On again (a bearer token may use the capture API too).
    let bearer = t.bearer();
    let on = t
        .raw(
            Method::PUT,
            "/api/v1/capture/projects/shop-api",
            &[("authorization", bearer.as_str()), ("content-type", "application/json")],
            json!({"state": "on"}).to_string().into_bytes(),
        )
        .await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.text);
    assert_eq!(
        t.hook(&hook_input(
            "pol-2",
            "UserPromptSubmit",
            json!({"prompt_id": "again", "prompt": "다시 켠 뒤"})
        ))
        .await
        .capture(),
        "recorded"
    );
    assert_eq!(t.kinds("pol-2").await, vec!["session_start", "prompt"]);
}

#[tokio::test]
async fn capture_policy_approved_only_holds_unknown_projects_as_pending() {
    let t = TestApp::new().await;
    let set = t
        .ui(Method::PUT, "/api/v1/capture/policy", Some(json!({"policy": "approved_only"})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.text);
    assert_eq!(set.body["policy"], "approved_only");

    for input in live_session("ap-1") {
        let r = t.hook(&input).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.capture(), "pending");
        if input["hook_event_name"] == "SessionStart" {
            assert!(r.body["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("승인"));
        }
    }
    assert_eq!(t.event_count("ap-1").await, 0);
    let listed = t.ui(Method::GET, "/api/v1/capture", None).await.body;
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
    assert_eq!(listed["projects"][0]["name"], "shop-api");
    assert_eq!(listed["projects"][0]["state"], "pending");
    assert_eq!(listed["projects"][0]["sessions"], 0);

    // Approved: from now on it is recorded (what was dropped stays dropped).
    t.ui(Method::PUT, "/api/v1/capture/projects/shop-api", Some(json!({"state": "on"})))
        .await;
    for input in live_session("ap-2") {
        assert_eq!(t.hook(&input).await.capture(), "recorded");
    }
    assert_eq!(t.entries("ap-2").await.len(), 1);

    // Forgetting the decision puts the project back under the policy.
    let gone = t.ui(Method::DELETE, "/api/v1/capture/projects/shop-api", None).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert_eq!(
        t.ui(Method::DELETE, "/api/v1/capture/projects/shop-api", None).await.status,
        StatusCode::NOT_FOUND
    );
    let again = t.hook(&hook_input("ap-3", "SessionStart", json!({"source": "startup"}))).await;
    assert_eq!(again.capture(), "pending");
    // A session that was already being recorded follows its project too.
    assert_eq!(
        t.hook(&hook_input(
            "ap-2",
            "UserPromptSubmit",
            json!({"prompt_id": "x", "prompt": "보류 중"})
        ))
        .await
        .capture(),
        "pending"
    );

    // Back to `all`: recorded without asking.
    t.ui(Method::PUT, "/api/v1/capture/policy", Some(json!({"policy": "all"}))).await;
    t.ui(Method::DELETE, "/api/v1/capture/projects/shop-api", None).await;
    assert_eq!(
        t.hook(&hook_input("ap-3", "SessionStart", json!({"source": "startup"})))
            .await
            .capture(),
        "recorded"
    );
}

#[tokio::test]
async fn capture_api_validates_and_needs_login() {
    let t = TestApp::new().await;
    assert_eq!(
        t.raw(Method::GET, "/api/v1/capture", &[], Vec::new()).await.status,
        StatusCode::UNAUTHORIZED
    );
    let bad_policy = t.ui(Method::PUT, "/api/v1/capture/policy", Some(json!({"policy": "some"}))).await;
    assert_eq!(bad_policy.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad_state = t
        .ui(Method::PUT, "/api/v1/capture/projects/x", Some(json!({"state": "pending"})))
        .await;
    assert_eq!(bad_state.status, StatusCode::UNPROCESSABLE_ENTITY);
    // A project can be switched off before its first session; names may be Korean.
    let pre = t
        .ui(
            Method::PUT,
            "/api/v1/capture/projects/%EB%B9%84%EA%B3%B5%EA%B0%9C",
            Some(json!({"state": "off"})),
        )
        .await;
    assert_eq!(pre.status, StatusCode::OK, "{}", pre.text);
    assert_eq!(pre.body["name"], "비공개");
    let r = t
        .hook_from("/home/u/비공개", &hook_input("v-1", "SessionStart", json!({"source": "startup"})))
        .await;
    assert_eq!(r.capture(), "off");
    // A cookie session from another site cannot change the policy.
    let cross = t
        .raw(
            Method::PUT,
            "/api/v1/capture/policy",
            &[
                ("cookie", t.cookie.as_str()),
                ("origin", "https://evil.example"),
                ("content-type", "application/json"),
            ],
            json!({"policy": "approved_only"}).to_string().into_bytes(),
        )
        .await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    assert_eq!(t.ui(Method::GET, "/api/v1/capture", None).await.body["policy"], "all");
}

// ---------------------------------------------------------------------------------------
// MCP over HTTP
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn mcp_handshake_and_tool_list() {
    let t = TestApp::new().await;
    let init = t
        .mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "2.1.335"}}}))
        .await;
    assert_eq!(init.status, StatusCode::OK, "{}", init.text);
    assert_eq!(init.headers.get("content-type").unwrap(), "application/json");
    assert!(init.headers.get("mcp-session-id").is_none());
    let result = &init.body["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "worktrail");
    assert!(result["capabilities"]["tools"].is_object());
    let instructions = result["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("요청이 없으면 호출하지 않는다") && instructions.contains("다섯 가지"),
        "{instructions}"
    );
    // A revision the server does not know: it answers with one it does.
    let newer = t
        .mcp(json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "2099-01-01"}}))
        .await;
    assert_eq!(newer.body["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(newer.body["id"], "a");

    // Notifications and responses: 202, no body.
    let note = t.mcp(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    assert_eq!(note.status, StatusCode::ACCEPTED);
    assert!(note.text.is_empty());
    let resp = t.mcp(json!({"jsonrpc": "2.0", "id": 3, "result": {}})).await;
    assert_eq!(resp.status, StatusCode::ACCEPTED);

    let ping = t
        .mcp_with(
            &[("mcp-protocol-version", "2025-06-18")],
            &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
        )
        .await;
    assert_eq!(ping.body, json!({"jsonrpc": "2.0", "id": 2, "result": {}}));

    let list = t.mcp(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"})).await;
    let tools = list.body["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|x| x["name"].as_str().unwrap()).collect();
    // The journal tools first; the workspace tools after them have their own tests.
    assert_eq!(
        names[..4],
        ["journal_note", "journal_memo", "journal_pause", "create_import_ticket"]
    );
    assert_eq!(names.len(), 12);
    let note = &tools[0];
    assert_eq!(note["inputSchema"]["required"], json!(["summary", "session_id"]));
    for field in [
        "summary",
        "done",
        "decisions",
        "tests_note",
        "remaining",
        "tags",
        "session_id",
        "date",
    ] {
        assert!(note["inputSchema"]["properties"][field].is_object(), "{field}");
    }
    let desc = note["description"].as_str().unwrap();
    assert!(
        desc.contains("스스로 호출하지 않는다") && desc.contains("작업 전체") && desc.contains("한국어"),
        "{desc}"
    );

    // A batch gets a batch back, without entries for notifications.
    let batch = t
        .mcp(json!([
            {"jsonrpc": "2.0", "id": 10, "method": "ping"},
            {"jsonrpc": "2.0", "method": "notifications/cancelled"},
            {"jsonrpc": "2.0", "id": 11, "method": "resources/list"}
        ]))
        .await;
    assert_eq!(batch.body.as_array().unwrap().len(), 2);
    assert_eq!(batch.body[1]["error"]["code"], -32601);
    let unknown_tool = t
        .mcp(json!({"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {"name": "nope", "arguments": {}}}))
        .await;
    assert_eq!(unknown_tool.body["error"]["code"], -32602);
    // The doubled slash of a server address with a trailing slash.
    let bearer = t.bearer();
    let doubled = t
        .raw(
            Method::POST,
            "//mcp",
            &[("authorization", bearer.as_str())],
            json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}).to_string().into_bytes(),
        )
        .await;
    assert_eq!(doubled.status, StatusCode::OK, "{}", doubled.text);
}

#[tokio::test]
async fn mcp_refuses_what_it_must() {
    let t = TestApp::new().await;
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string().into_bytes();
    // No token, a wrong token, and a browser cookie: 401 with a challenge.
    for headers in [
        vec![],
        vec![("authorization", "Bearer wt_wrong")],
        vec![("cookie", t.cookie.as_str())],
    ] {
        let r = t.raw(Method::POST, "/mcp", &headers, ping.clone()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        assert!(r.headers.get("www-authenticate").unwrap().to_str().unwrap().starts_with("Bearer"));
    }
    // An upload ticket is not a token.
    let (ticket, _) = workspace_server::transcript_import::create_ticket(&t.state.db, None).await.unwrap();
    let with_ticket = t
        .raw(
            Method::POST,
            "/mcp",
            &[("authorization", &format!("Bearer {ticket}"))],
            ping.clone(),
        )
        .await;
    assert_eq!(with_ticket.status, StatusCode::UNAUTHORIZED);

    // No event stream, no session to delete.
    let bearer = t.bearer();
    for method in [Method::GET, Method::DELETE] {
        let r = t.raw(method, "/mcp", &[("authorization", bearer.as_str())], Vec::new()).await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(r.headers.get("allow").unwrap(), "POST");
    }
    // A page of another site.
    let cross = t
        .mcp_with(
            &[("origin", "https://evil.example")],
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    let same = t
        .mcp_with(
            &[("origin", &format!("http://{HOST}"))],
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(same.status, StatusCode::OK);
    // A protocol revision this server does not speak, and the stateless revision's probe:
    // 400, so a client that knows both falls back to `initialize`.
    let future = t
        .mcp_with(
            &[("mcp-protocol-version", "2026-07-28")],
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(future.status, StatusCode::BAD_REQUEST);
    assert_eq!(future.body["error"]["code"], -32600);
    let discover = t.mcp(json!({"jsonrpc": "2.0", "id": 9, "method": "server/discover"})).await;
    assert_eq!(discover.status, StatusCode::BAD_REQUEST);
    assert_eq!(discover.body["error"]["code"], -32601);
    assert_eq!(discover.body["id"], 9);
    let garbage = t
        .raw(Method::POST, "/mcp", &[("authorization", bearer.as_str())], b"{".to_vec())
        .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST);
    assert_eq!(garbage.body["error"]["code"], -32700);
    // OAuth discovery probes get a plain "not here", not the web page.
    let probe = t
        .raw(Method::GET, "/.well-known/oauth-protected-resource/mcp", &[], Vec::new())
        .await;
    assert_eq!(probe.status, StatusCode::NOT_FOUND);
    assert_eq!(probe.body["error"], "not_found");
}

#[tokio::test]
async fn journal_note_over_http_attaches_to_the_named_session_or_falls_back() {
    let t = TestApp::new().await;
    // Nothing recorded yet: nowhere to put it.
    let (text, is_error) = t.tool("journal_note", json!({"summary": "아무 세션도 없음"})).await;
    assert!(is_error, "{text}");
    assert!(text.contains("session_id 가 없고"), "{text}");

    let live: Vec<Value> = live_session("note-1")
        .into_iter()
        .filter(|i| i["hook_event_name"] != "SessionEnd")
        .collect();
    for input in &live {
        t.hook(input).await;
    }
    let (text, is_error) = t
        .tool(
            "journal_note",
            json!({"session_id": "note-1", "summary": "로그인 5회 실패 시 잠금",
                   "done": ["handle_login 수정", "잠금 테스트 추가"],
                   "decisions": [{"choice": "메모리 카운터", "reason": "단일 서버"}],
                   "tests_note": "cargo test auth 통과", "remaining": ["해제 화면"], "tags": ["인증"]}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert!(text.contains("기록했습니다") && text.contains("note-1"), "{text}");
    assert!(!text.contains("가장 최근"), "{text}");
    let e = &t.entries("note-1").await[0];
    assert_eq!(e["title"], "로그인 5회 실패 시 잠금");
    assert_eq!(e["tags"], json!(["인증"]));
    assert_eq!(e["facts"]["has_narrative"], true);
    let body = e["body_md"].as_str().unwrap();
    for heading in ["## 요약", "## 한 일", "## 최종 선택과 이유", "## 테스트", "## 남은 일"] {
        assert!(body.contains(heading), "{heading} missing in {body}");
    }
    // The same call again changes nothing.
    let count = t.event_count("note-1").await;
    let (again, _) = t
        .tool(
            "journal_note",
            json!({"session_id": "note-1", "summary": "로그인 5회 실패 시 잠금",
                   "done": ["handle_login 수정", "잠금 테스트 추가"],
                   "decisions": [{"choice": "메모리 카운터", "reason": "단일 서버"}],
                   "tests_note": "cargo test auth 통과", "remaining": ["해제 화면"], "tags": ["인증"]}),
        )
        .await;
    assert!(again.contains("이미 기록"), "{again}");
    assert_eq!(t.event_count("note-1").await, count);

    // No session id, or one the server has nothing for: the most recently active session
    // of this token, and the result says so.
    t.hook_from(
        "/home/u/work/blog",
        &hook_input("note-2", "SessionStart", json!({"source": "startup"})),
    )
    .await;
    t.hook_from(
        "/home/u/work/blog",
        &hook_input("note-2", "UserPromptSubmit", json!({"prompt_id": "n2", "prompt": "글 목록 고쳐줘"})),
    )
    .await;
    let (text, is_error) = t.tool("journal_note", json!({"summary": "글 목록 정렬 수정"})).await;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("session_id 가 없어") && text.contains("note-2") && text.contains("blog"),
        "{text}"
    );
    assert_eq!(t.entries("note-2").await[0]["title"], "글 목록 정렬 수정");
    let (text, is_error) = t
        .tool(
            "journal_note",
            json!({"session_id": "never-seen", "summary": "글 목록 정렬 수정 2"}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("never-seen") && text.contains("기록이 서버에 없어") && text.contains("note-2"),
        "{text}"
    );
    assert_eq!(t.entries("note-2").await[0]["title"], "글 목록 정렬 수정 2");
    assert_eq!(t.entries("note-1").await[0]["title"], "로그인 5회 실패 시 잠금");

    // Another token has no recent session of its own to fall back on.
    let other = auth::create_token(&t.state.db, "other-laptop").await.unwrap();
    let r = t
        .raw(
            Method::POST,
            "/mcp",
            &[("authorization", &format!("Bearer {other}"))],
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "journal_note", "arguments": {"summary": "남의 세션"}}})
                .to_string()
                .into_bytes(),
        )
        .await;
    assert_eq!(r.body["result"]["isError"], true, "{}", r.text);

    // A missing summary is a tool error, not a protocol error.
    let (text, is_error) = t.tool("journal_note", json!({"session_id": "note-1"})).await;
    assert!(is_error, "{text}");
}

#[tokio::test]
async fn journal_note_never_lands_on_another_session_when_recording_is_off() {
    let t = TestApp::new().await;
    for input in live_session("on-1").into_iter().take(3) {
        t.hook(&input).await;
    }
    t.ui(Method::PUT, "/api/v1/capture/projects/secret-proj", Some(json!({"state": "off"})))
        .await;
    let r = t
        .hook_from(
            "/home/u/secret-proj",
            &hook_input("off-1", "SessionStart", json!({"source": "startup"})),
        )
        .await;
    assert_eq!(r.capture(), "off");
    // Claude calls the tool anyway, with the id it was told.
    let (text, is_error) = t
        .tool("journal_note", json!({"session_id": "off-1", "summary": "비공개 작업"}))
        .await;
    assert!(is_error, "{text}");
    assert!(text.contains("secret-proj") && text.contains("꺼져"), "{text}");
    assert_eq!(t.entries("on-1").await[0]["facts"]["has_narrative"], false);

    // A session of a project switched off later keeps its entry but takes no more notes.
    t.ui(Method::PUT, "/api/v1/capture/projects/shop-api", Some(json!({"state": "off"})))
        .await;
    let (text, is_error) = t.tool("journal_note", json!({"session_id": "on-1", "summary": "꺼진 뒤"})).await;
    assert!(is_error, "{text}");
    // And nothing is left to fall back on.
    let (text, is_error) = t.tool("journal_note", json!({"summary": "어디로도 가면 안 됨"})).await;
    assert!(is_error, "{text}");
    assert_eq!(t.entries("on-1").await[0]["facts"]["has_narrative"], false);
}

#[tokio::test]
async fn memo_and_pause_tools_replace_the_native_commands() {
    let t = TestApp::new().await;
    for input in live_session("mp-1").into_iter().take(2) {
        t.hook(&input).await;
    }
    // note skill: a manual entry for today, in the session's project.
    let (text, is_error) = t
        .tool(
            "journal_memo",
            json!({"text": format!("배포 일정 확인함\n금요일 오후, 키 {SECRET}"), "session_id": "mp-1"}),
        )
        .await;
    assert!(!is_error, "{text}");
    let list = t.ui(Method::GET, "/api/v1/items?kind=entry", None).await.body;
    let memo = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["source"] == "manual")
        .expect("memo entry");
    assert_eq!(memo["title"], "배포 일정 확인함");
    assert_eq!(memo["project"], "shop-api");
    assert_eq!(memo["status"], "final");
    assert_eq!(memo["local_date"], t.state.cfg.local_date(now_ms()));
    assert!(!t.everything_stored().await.contains("AbCdEfGhIjKl"));
    let (text, is_error) = t.tool("journal_memo", json!({"text": "  "})).await;
    assert!(is_error, "{text}");

    // pause skill: the session's events are dropped until it is resumed.
    let (text, is_error) = t.tool("journal_pause", json!({"session_id": "mp-1"})).await;
    assert!(!is_error, "{text}");
    let dropped = t
        .hook(&hook_input(
            "mp-1",
            "UserPromptSubmit",
            json!({"prompt_id": "mp-p2", "prompt": "기록하지 말 것"}),
        ))
        .await;
    assert_eq!(dropped.capture(), "paused");
    let (text, is_error) = t.tool("journal_note", json!({"session_id": "mp-1", "summary": "멈춘 동안"})).await;
    assert!(is_error, "{text}");
    // A paused session is not a fallback target either.
    let (text, is_error) = t.tool("journal_note", json!({"summary": "멈춘 동안 2"})).await;
    assert!(is_error, "{text}");
    let (text, is_error) = t.tool("journal_pause", json!({"session_id": "mp-1", "resume": true})).await;
    assert!(!is_error, "{text}");
    let back = t
        .hook(&hook_input(
            "mp-1",
            "UserPromptSubmit",
            json!({"prompt_id": "mp-p3", "prompt": "다시 기록"}),
        ))
        .await;
    assert_eq!(back.capture(), "recorded");
    let prompts = t.entries("mp-1").await[0]["facts"]["prompts"].clone();
    assert_eq!(prompts.as_array().unwrap().len(), 2);
    assert!(!prompts.to_string().contains("기록하지 말 것"));
    let (text, is_error) = t.tool("journal_pause", json!({"session_id": "nobody"})).await;
    assert!(is_error, "{text}");
}

// ---------------------------------------------------------------------------------------
// Transcript import
// ---------------------------------------------------------------------------------------

/// Builds transcript lines with the structure of Claude Code 2.1.335.
struct Transcript {
    session: String,
    cwd: String,
    lines: Vec<String>,
    n: u32,
}

impl Transcript {
    fn new(session: &str) -> Transcript {
        let mut t = Transcript {
            session: session.to_string(),
            cwd: "/home/u/work/shop-api".to_string(),
            lines: Vec::new(),
            n: 0,
        };
        // What a real file starts with: lines that carry nothing for the journal.
        t.lines
            .push(json!({"type": "session-owner", "accountUuid": "acc", "organizationUuid": "org", "sessionId": session}).to_string());
        t.lines
            .push(json!({"type": "bridge-session", "bridgeSessionId": "b", "lastSequenceNum": 1, "sessionId": session}).to_string());
        t
    }

    /// The title lines Claude Code writes (again and again) for a named session.
    fn titled(&mut self, title: &str) {
        let s = self.session.clone();
        self.lines
            .push(json!({"type": "custom-title", "customTitle": title, "sessionId": s}).to_string());
        self.lines
            .push(json!({"type": "agent-name", "agentName": title, "sessionId": s}).to_string());
    }

    fn base(&mut self, kind: &str, ts: i64) -> Value {
        self.n += 1;
        json!({
            "type": kind, "uuid": format!("{}-u{}", self.session, self.n), "parentUuid": format!("{}-u{}", self.session, self.n - 1),
            "timestamp": fmt_ts(ts), "sessionId": self.session, "isSidechain": false, "userType": "external",
            "entrypoint": "claude-desktop", "cwd": self.cwd, "version": "2.1.335", "gitBranch": "feat/login", "dataFlowOn": true,
        })
    }

    fn push(&mut self, mut line: Value, extra: Value) {
        for (k, v) in extra.as_object().unwrap() {
            line[k] = v.clone();
        }
        self.lines.push(line.to_string());
    }

    fn prompt(&mut self, ts: i64, prompt_id: &str, text: &str) {
        let line = self.base("user", ts);
        self.push(
            line,
            json!({"promptId": prompt_id, "origin": {"kind": "human"}, "promptSource": "sdk", "permissionMode": "default",
                   "message": {"role": "user", "content": text}}),
        );
    }

    fn tool_use(&mut self, ts: i64, id: &str, name: &str, input: Value) {
        let line = self.base("assistant", ts);
        self.push(
            line,
            json!({"requestId": "req", "message": {"id": "msg", "type": "message", "role": "assistant", "model": "claude-sonnet-4-6",
                   "stop_reason": "tool_use", "content": [{"type": "tool_use", "id": id, "name": name, "input": input}], "usage": {}}}),
        );
    }

    fn tool_result(&mut self, ts: i64, prompt_id: &str, id: &str, content: &str, is_error: bool, result: Value) {
        let line = self.base("user", ts);
        self.push(
            line,
            json!({"promptId": prompt_id, "sourceToolAssistantUUID": "x", "toolUseResult": result,
                   "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error}]}}),
        );
    }

    fn edit(&mut self, ts: i64, prompt_id: &str, id: &str, tool: &str, path: &str) {
        self.tool_use(
            ts,
            id,
            tool,
            json!({"file_path": path, "old_string": "PRIVATE-OLD-TEXT", "new_string": "PRIVATE-NEW-TEXT", "content": "PRIVATE-FILE-BODY"}),
        );
        self.tool_result(
            ts + 500,
            prompt_id,
            id,
            "The file has been updated.",
            false,
            json!({"filePath": path, "structuredPatch": []}),
        );
    }

    fn bash_ok(&mut self, ts: i64, prompt_id: &str, id: &str, command: &str, stdout: &str) {
        self.tool_use(ts, id, "Bash", json!({"command": command, "description": "설명"}));
        self.tool_result(
            ts + 2_000,
            prompt_id,
            id,
            stdout,
            false,
            json!({"stdout": stdout, "stderr": "", "interrupted": false, "isImage": false, "noOutputExpected": false}),
        );
    }

    fn bash_failed(&mut self, ts: i64, prompt_id: &str, id: &str, command: &str, error: &str) {
        self.tool_use(ts, id, "Bash", json!({"command": command, "description": "설명"}));
        self.tool_result(ts + 2_000, prompt_id, id, error, true, json!(format!("Error: {error}")));
    }

    fn turn_end(&mut self, ts: i64, text: &str) {
        let line = self.base("assistant", ts);
        self.push(
            line,
            json!({"message": {"id": "msg", "role": "assistant", "model": "claude-sonnet-4-6", "stop_reason": "end_turn",
                   "content": [{"type": "text", "text": text}], "usage": {}}}),
        );
    }

    fn compaction(&mut self, ts: i64) {
        let line = self.base("system", ts);
        self.push(
            line,
            json!({"subtype": "compact_boundary", "level": "info", "compactMetadata": {"trigger": "auto", "preTokens": 150000}}),
        );
        let summary = self.base("user", ts + 10);
        self.push(summary, json!({"promptId": "sum", "isCompactSummary": true, "isVisibleInTranscriptOnly": true, "message": {"role": "user", "content": "이전 대화 요약"}}));
    }

    fn noise(&mut self, ts: i64) {
        let s = self.session.clone();
        self.lines
            .push(json!({"type": "api-request", "sessionId": s, "timestamp": fmt_ts(ts), "params": {"big": "x".repeat(2000)}}).to_string());
        self.lines
            .push(json!({"type": "file-history-snapshot", "messageId": "m", "snapshot": {}}).to_string());
        self.lines
            .push(json!({"type": "last-prompt", "lastPrompt": "PRIVATE-LAST-PROMPT", "sessionId": s}).to_string());
    }
}

fn ts(s: &str) -> i64 {
    workspace_core::time::parse_ts(s).unwrap()
}

/// A past session that crosses the 04:00 day boundary (Asia/Seoul): it starts at 03:20
/// local time on the journal day 2026-12-05 and goes on until 04:40, journal day 12-06.
fn past_session(session: &str) -> Transcript {
    let mut t = Transcript::new(session);
    let a = ts("2026-12-05T18:20:00Z");
    t.prompt(
        a,
        &format!("{session}-p1"),
        &format!("로그인 5회 실패 시 잠금 처리 추가해줘. 테스트 키는 {SECRET}"),
    );
    t.edit(
        a + 60_000,
        &format!("{session}-p1"),
        &format!("toolu_{session}_e1"),
        "Edit",
        "/home/u/work/shop-api/src/auth.rs",
    );
    t.edit(
        a + 90_000,
        &format!("{session}-p1"),
        &format!("toolu_{session}_e2"),
        "Write",
        "/home/u/work/shop-api/tests/lock.rs",
    );
    t.noise(a + 100_000);
    t.bash_failed(
        a + 120_000,
        &format!("{session}-p1"),
        &format!("toolu_{session}_t1"),
        "cargo test auth",
        "Exit code 101\nrunning 4 tests\ntest result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured",
    );
    // A line cut off in the middle, as after a crash.
    t.lines
        .push("{\"type\": \"user\", \"sessionId\": \"".to_string() + session + "\", \"message\": {\"content\": \"끊긴 줄");
    t.edit(
        a + 180_000,
        &format!("{session}-p1"),
        &format!("toolu_{session}_e3"),
        "Edit",
        "/home/u/work/shop-api/src/auth.rs",
    );
    t.bash_ok(
        a + 240_000,
        &format!("{session}-p1"),
        &format!("toolu_{session}_t2"),
        "cargo test auth",
        "running 4 tests\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured",
    );
    t.turn_end(a + 300_000, "잠금 처리를 넣고 테스트를 통과시켰습니다.");
    t.compaction(a + 600_000);
    // After 04:00 local time: the next journal day.
    let b = ts("2026-12-05T19:20:00Z");
    t.prompt(b, &format!("{session}-p2"), "커밋해줘");
    t.bash_ok(
        b + 30_000,
        &format!("{session}-p2"),
        &format!("toolu_{session}_c1"),
        "git commit -am 'feat: 로그인 잠금'",
        "[feat/login 9f8e7d6] feat: 로그인 잠금\n 2 files changed",
    );
    t.turn_end(b + 60_000, "커밋했습니다.");
    t
}

#[tokio::test]
async fn import_lands_a_past_session_on_the_days_it_happened() {
    let t = TestApp::new().await;
    let file = past_session("old-a");
    let r = t.import("", &file.lines).await;
    assert_eq!(r.body["lines"]["broken"], 1, "{}", r.text);
    assert!(r.body["lines"]["ignored"].as_u64().unwrap() >= 5);
    assert_eq!(r.body["dry_run"], false);
    let s = &r.body["sessions"][0];
    assert_eq!(s["session_id"], "old-a");
    assert_eq!(s["project"], "shop-api");
    assert_eq!(s["state"], "imported");
    assert_eq!(s["events"]["duplicate"], 0);
    assert_eq!(s["events"]["covered_by_live"], 0);
    assert_eq!(s["first_at"], "2026-12-05T18:20:00.000Z");
    let days: Vec<&str> = s["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["local_date"].as_str().unwrap())
        .collect();
    assert_eq!(days, vec!["2026-12-05", "2026-12-06"]);
    // (The start and the first prompt carry the same time, the time of the first line.)
    assert_eq!(
        t.kinds("old-a").await[2..],
        [
            "file_edit",
            "file_edit",
            "bash_failed",
            "file_edit",
            "bash",
            "stop",
            "compact",
            "prompt",
            "bash",
            "stop",
            "session_end"
        ]
    );
    assert_eq!(s["events"]["new"], 13);

    let entries = t.entries("old-a").await;
    assert_eq!(entries.len(), 2);
    let (first, second) = (&entries[0], &entries[1]);
    assert_eq!(first["local_date"], "2026-12-05");
    assert_eq!(first["start_at"], "2026-12-05T18:20:00.000Z");
    assert_eq!(first["project"], "shop-api");
    assert_eq!(first["source"], "claude_code");
    let f = &first["facts"];
    // The flag a UI can show as "가져옴".
    assert_eq!(f["origin"], "import");
    assert_eq!(f["git"]["branch"], "feat/login");
    assert_eq!(f["git"]["root_name"], "shop-api");
    assert!(
        f["prompts"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("로그인 5회 실패 시 잠금 처리 추가해줘")
    );
    assert_eq!(f["prompts"][0]["ts"], "2026-12-05T18:20:00.000Z");
    assert_eq!(
        f["files"],
        json!([{"path": "src/auth.rs", "edits": 2, "via": "tool"}, {"path": "tests/lock.rs", "edits": 1, "via": "tool"}])
    );
    let tests: Vec<&str> = f["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["status"].as_str().unwrap())
        .collect();
    assert_eq!(tests, vec!["failed", "passed"]);
    assert!(
        first["body_md"]
            .as_str()
            .unwrap()
            .contains("잠금 처리를 넣고 테스트를 통과시켰습니다.")
    );

    assert_eq!(second["local_date"], "2026-12-06");
    assert_eq!(second["status"], "final");
    assert_eq!(second["facts"]["origin"], "import");
    assert_eq!(second["facts"]["prompts"][0]["text"], "커밋해줘");
    assert_eq!(
        second["facts"]["git"]["commits"],
        json!([{"sha": "9f8e7d6", "subject": "feat: 로그인 잠금"}])
    );
    // Nothing landed on today.
    let today = t.state.cfg.local_date(now_ms());
    assert!(entries.iter().all(|e| e["local_date"] != today.as_str()));

    // The secret, file contents, edit strings and lines of other kinds are nowhere.
    let stored = t.everything_stored().await;
    for private in ["AbCdEfGhIjKl", "PRIVATE-", "끊긴 줄", "이전 대화 요약"] {
        assert!(!stored.contains(private), "{private} was stored");
    }
    // The project shows up in the capture list, and the session knows its project.
    let capture = t.ui(Method::GET, "/api/v1/capture", None).await.body;
    assert_eq!(capture["projects"][0]["name"], "shop-api");
    assert_eq!(capture["projects"][0]["last_event_at"], "2026-12-05T19:21:00.000Z");
}

#[tokio::test]
async fn importing_the_same_file_again_adds_nothing() {
    let t = TestApp::new().await;
    let file = past_session("old-b");
    let first = t.import("", &file.lines).await;
    let count = t.event_count("old-b").await;
    let before = t.entries("old-b").await;

    let again = t.import("", &file.lines).await;
    let s = &again.body["sessions"][0];
    assert_eq!(s["state"], "unchanged");
    assert_eq!(s["events"]["new"], 0);
    assert_eq!(s["events"]["duplicate"], first.body["sessions"][0]["events"]["new"]);
    assert_eq!(s["entries"], first.body["sessions"][0]["entries"]);
    assert_eq!(t.event_count("old-b").await, count);
    let after = t.entries("old-b").await;
    assert_eq!(after.len(), 2);
    for (a, b) in after.iter().zip(&before) {
        assert_eq!(a["facts"], b["facts"]);
        assert_eq!(a["updated_at"], b["updated_at"]);
    }

    // Compressed, it is the same file.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(file.lines.join("\n").as_bytes()).unwrap();
    let packed = gz.finish().unwrap();
    let r = t.import_as(&t.bearer(), "", packed.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["sessions"][0]["state"], "unchanged");
    assert_eq!(r.body["lines"], first.body["lines"]);
    assert_eq!(t.event_count("old-b").await, count);
    // A damaged archive is refused, not half-read into the journal.
    let broken = t.import_as(&t.bearer(), "", packed[..packed.len() / 2].to_vec()).await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST, "{}", broken.text);

    // The file grew (the session went on without capture): only the new part is added.
    let mut grown = past_session("old-b");
    let c = ts("2026-12-05T20:00:00Z");
    grown.prompt(c, "old-b-p3", "README 도 고쳐줘");
    grown.edit(c + 30_000, "old-b-p3", "toolu_old-b_e9", "Edit", "/home/u/work/shop-api/README.md");
    let more = t.import("", &grown.lines).await;
    let s = &more.body["sessions"][0];
    assert_eq!(s["state"], "imported");
    // The prompt, the edit, and the session's new end.
    assert_eq!(s["events"]["new"], 3);
    let entries = t.entries("old-b").await;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["facts"]["prompts"].as_array().unwrap().len(), 2);
    assert_eq!(entries[1]["status"], "final");

    // The plain-text form for shell scripts: one tab-separated line per session.
    let text = t.import_as(&t.bearer(), "format=text", grown.lines.join("\n").into_bytes()).await;
    assert_eq!(text.status, StatusCode::OK);
    assert!(
        text.headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    let mut rows = text.text.lines();
    let cols: Vec<&str> = rows.next().unwrap().split('\t').collect();
    assert_eq!(cols[..5], ["old-b", "unchanged", "0", "15", "0"]);
    assert_eq!(cols[7..], ["2026-12-05,2026-12-06", "shop-api"]);
    assert!(rows.next().unwrap().starts_with("# lines="));

    // A dry run reports and stores nothing.
    let fresh = past_session("old-c");
    let dry = t.import("dry_run=1", &fresh.lines).await;
    assert_eq!(dry.body["dry_run"], true);
    assert_eq!(dry.body["sessions"][0]["state"], "imported");
    assert_eq!(dry.body["sessions"][0]["events"]["new"], 13);
    assert_eq!(t.event_count("old-c").await, 0);
    assert!(t.entries("old-c").await.is_empty());
}

fn entry_titles(entries: &[Value]) -> Vec<&str> {
    entries.iter().map(|e| e["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn the_session_title_names_the_entries_and_follows_a_rename() {
    let t = TestApp::new().await;
    // Imported before titles were read: the entries are named after prompts.
    let plain = past_session("named-1");
    let first = t.import("", &plain.lines).await;
    assert_eq!(first.body["sessions"][0]["title"], Value::Null);
    let stored = first.body["sessions"][0]["events"]["new"].as_u64().unwrap();
    let count = t.event_count("named-1").await;
    let before = t.entries("named-1").await;
    assert!(
        before[0]["title"]
            .as_str()
            .unwrap()
            .starts_with("로그인 5회 실패 시 잠금 처리 추가해줘")
    );
    assert_eq!(before[1]["title"], "커밋해줘");

    // The same file again, now read with its title: the title is all that is added.
    let mut named = past_session("named-1");
    named.titled("로그인 잠금 작업");
    let dry = t.import("dry_run=1", &named.lines).await;
    assert_eq!(dry.body["sessions"][0]["state"], "imported");
    assert_eq!(dry.body["sessions"][0]["events"]["new"], 1);
    assert_eq!(t.event_count("named-1").await, count);
    let again = t.import("", &named.lines).await;
    let s = &again.body["sessions"][0];
    assert_eq!(s["state"], "imported", "{}", again.text);
    assert_eq!(s["title"], "로그인 잠금 작업");
    assert_eq!(s["events"]["new"], 1);
    assert_eq!(s["events"]["duplicate"], stored);
    assert_eq!(t.event_count("named-1").await, count + 1);
    assert_eq!(t.kinds("named-1").await.iter().filter(|k| *k == "session_title").count(), 1);
    let after = t.entries("named-1").await;
    // The second day has no prompt that names work ("커밋해줘" is too short to say much).
    assert_eq!(entry_titles(&after), vec!["로그인 잠금 작업", "로그인 잠금 작업"]);
    assert_eq!(s["entries"][0]["title"], "로그인 잠금 작업");
    for (a, b) in after.iter().zip(&before) {
        assert_eq!(a["id"], b["id"]);
        assert_eq!(a["facts"], b["facts"]);
        assert_eq!(a["body_md"], b["body_md"]);
        assert_eq!(a["status"], b["status"]);
        assert_eq!(a["start_at"], b["start_at"]);
        assert_eq!(a["end_at"], b["end_at"]);
    }

    // Once more: nothing.
    let same = t.import("", &named.lines).await;
    let s = &same.body["sessions"][0];
    assert_eq!(s["state"], "unchanged");
    assert_eq!(s["events"]["new"], 0);
    assert_eq!(s["events"]["duplicate"], stored + 1);
    assert_eq!(t.event_count("named-1").await, count + 1);
    assert_eq!(t.entries("named-1").await[0]["updated_at"], after[0]["updated_at"]);

    // The session was renamed: the stored title is replaced, not added to.
    let mut renamed = past_session("named-1");
    renamed.titled("로그인 잠금 작업");
    renamed.titled("계정 잠금과 해제");
    let r = t.import("", &renamed.lines).await;
    let s = &r.body["sessions"][0];
    assert_eq!(s["state"], "imported");
    assert_eq!(s["events"]["new"], 1);
    assert_eq!(t.event_count("named-1").await, count + 1);
    assert_eq!(
        entry_titles(&t.entries("named-1").await),
        vec!["계정 잠금과 해제", "계정 잠금과 해제"]
    );

    // A write-up still goes first, and still lands on the day of the work.
    let note = t
        .raw(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/named-1/narrative",
            &[("authorization", t.bearer().as_str()), ("content-type", "application/json")],
            json!({"summary": "잠금 커밋 정리"}).to_string().into_bytes(),
        )
        .await;
    assert_eq!(note.status, StatusCode::OK, "{}", note.text);
    assert_eq!(note.body["local_date"], "2026-12-06");
    let entries = t.entries("named-1").await;
    assert_eq!(entry_titles(&entries), vec!["계정 잠금과 해제", "잠금 커밋 정리"]);
    assert_eq!(entries[1]["status"], "final");
    assert_eq!(entries[1]["facts"]["origin"], "import");
}

#[tokio::test]
async fn a_title_set_by_hand_survives_the_session_title_and_a_refold() {
    let t = TestApp::new().await;
    let plain = past_session("named-2");
    t.import("", &plain.lines).await;
    let entries = t.entries("named-2").await;
    let path = format!("/api/v1/items/{}", entries[0]["id"].as_str().unwrap());
    let edited = t.ui(Method::PATCH, &path, Some(json!({"title": "내가 붙인 제목"}))).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text);
    assert_eq!(edited.body["locked_fields"], json!(["title"]));

    // The second day is put on the status board.
    let second = format!("/api/v1/items/{}", entries[1]["id"].as_str().unwrap());
    let on_board = t.ui(Method::PATCH, &second, Some(json!({"work_state": "doing"}))).await;
    assert_eq!(on_board.status, StatusCode::OK, "{}", on_board.text);
    assert_eq!(on_board.body["locked_fields"], json!([]));

    let mut named = past_session("named-2");
    named.titled("로그인 잠금 작업");
    t.import("", &named.lines).await;
    let after = t.entries("named-2").await;
    assert_eq!(entry_titles(&after), vec!["내가 붙인 제목", "로그인 잠금 작업"]);
    // The import re-folded the session: the board state is still there.
    assert_eq!(after[1]["work_state"], "doing");
    assert_eq!(after[1]["work_state_at"], on_board.body["work_state_at"]);

    // Entries folded under the old rule (titled after whatever came first) and a stored
    // prompt that is harness text: `refold` applies the current rule to what is stored.
    let now = now_ms();
    let events = json!([
        {"id": "rf-1", "ts": fmt_ts(now - 60_000), "kind": "session_start", "payload": {"source": "startup", "project": "shop-api"}},
        {"id": "rf-2", "ts": fmt_ts(now - 50_000), "kind": "prompt", "payload": {"text": "[Request interrupted by user]"}},
        {"id": "rf-3", "ts": fmt_ts(now - 40_000), "kind": "prompt", "payload": {"text": "/model claude-x"}},
        {"id": "rf-4", "ts": fmt_ts(now - 30_000), "kind": "prompt", "payload": {"text": "검색 결과 정렬을 최신순으로 바꿔줘"}},
    ]);
    let ing = t
        .raw(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/refold-1/events",
            &[("authorization", t.bearer().as_str()), ("content-type", "application/json")],
            json!({"client_version": "test", "events": events}).to_string().into_bytes(),
        )
        .await;
    assert_eq!(ing.status, StatusCode::OK, "{}", ing.text);
    let live_id = ing.body["entry_ids"][0].as_str().unwrap().to_string();
    sqlx::query("UPDATE item SET title = '[Request interrupted by user]' WHERE id = ?1")
        .bind(&live_id)
        .execute(&t.state.db.w)
        .await
        .unwrap();

    let r = workspace_server::reindex::refold(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(r.sessions, 2);
    assert_eq!(r.entries, 3);
    assert_eq!(r.retitled, 1);
    assert_eq!(r.changed, 1);
    assert_eq!(r.kept_titles, 1);
    assert_eq!(
        entry_titles(&t.entries("refold-1").await),
        vec!["검색 결과 정렬을 최신순으로 바꿔줘"]
    );
    let kept = t.entries("named-2").await;
    assert_eq!(entry_titles(&kept), vec!["내가 붙인 제목", "로그인 잠금 작업"]);
    assert_eq!(kept[0]["locked_fields"], json!(["title"]));
    assert_eq!(kept[1]["work_state"], "doing");
    // A second run finds nothing to do.
    let r = workspace_server::reindex::refold(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!((r.changed, r.retitled, r.kept_titles), (0, 0, 1));
}

#[tokio::test]
async fn import_reads_typed_text_below_harness_blocks_and_skips_harness_lines() {
    let t = TestApp::new().await;
    let mut f = Transcript::new("typed-1");
    let a = ts("2026-12-05T02:00:00Z");
    f.prompt(a, "typed-1-p1", "<system-reminder>\nToday is Saturday.\n</system-reminder>");
    f.prompt(a + 1_000, "typed-1-p2", "[Request interrupted by user]");
    f.prompt(
        a + 2_000,
        "typed-1-p3",
        "<system-reminder>\ncontext\n</system-reminder>\n\n검색 결과 정렬을 최신순으로 바꿔줘",
    );
    f.prompt(a + 3_000, "typed-1-p4", "[Request interrupted by user for tool use]");
    f.prompt(a + 4_000, "typed-1-p5", "다시 시도해 주세요");
    f.turn_end(a + 60_000, "정렬을 바꿨습니다.");
    t.import("", &f.lines).await;
    let entries = t.entries("typed-1").await;
    let prompts: Vec<&str> = entries[0]["facts"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert_eq!(prompts, vec!["검색 결과 정렬을 최신순으로 바꿔줘", "다시 시도해 주세요"]);
    assert_eq!(entries[0]["title"], "검색 결과 정렬을 최신순으로 바꿔줘");
}

/// The transcript of a session that the hooks also reported, with times near now so the
/// "same kind, close in time" rule has something to compare.
fn transcript_of_live_session(session: &str, start: i64) -> Transcript {
    let mut t = Transcript::new(session);
    let p1 = format!("{session}-p1");
    t.prompt(start, &p1, "로그인 5회 실패 시 잠금 처리 추가해줘");
    t.edit(
        start + 1_000,
        &p1,
        &format!("toolu_{session}_edit"),
        "Edit",
        "/home/u/work/shop-api/src/auth.rs",
    );
    t.edit(
        start + 2_000,
        &p1,
        &format!("toolu_{session}_write"),
        "Write",
        "/home/u/work/shop-api/tests/lock.rs",
    );
    t.bash_failed(
        start + 3_000,
        &p1,
        &format!("toolu_{session}_fail"),
        "cargo test auth",
        "Exit code 101\nrunning 4 tests\ntest result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured",
    );
    t.bash_ok(
        start + 6_000,
        &p1,
        &format!("toolu_{session}_pass"),
        "cargo test auth",
        "running 4 tests\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured",
    );
    t.bash_ok(
        start + 9_000,
        &p1,
        &format!("toolu_{session}_commit"),
        "git commit -am 'feat: 로그인 잠금'",
        "[feat/login 1a2b3c4] feat: 로그인 잠금\n 2 files changed, 30 insertions(+)",
    );
    t.tool_use(
        start + 12_000,
        &format!("toolu_{session}_ps"),
        "PowerShell",
        json!({"command": "Get-ChildItem src"}),
    );
    t.tool_result(
        start + 13_000,
        &p1,
        &format!("toolu_{session}_ps"),
        "auth.rs",
        false,
        json!({"stdout": "auth.rs", "stderr": ""}),
    );
    t.edit(
        start + 14_000,
        &p1,
        &format!("toolu_{session}_nb"),
        "NotebookEdit",
        "/home/u/work/shop-api/notes/analysis.ipynb",
    );
    t.compaction(start + 15_000);
    t.turn_end(start + 16_000, "handle_login 에 잠금 처리를 넣었습니다.");
    t
}

#[tokio::test]
async fn import_after_live_capture_adds_no_duplicate_facts() {
    let t = TestApp::new().await;
    for input in live_session("both-1") {
        assert_eq!(t.hook(&input).await.capture(), "recorded");
    }
    let count = t.event_count("both-1").await;
    let before = t.entries("both-1").await;

    let file = transcript_of_live_session("both-1", now_ms() - 20_000);
    let r = t.import("", &file.lines).await;
    let s = &r.body["sessions"][0];
    assert_eq!(s["state"], "unchanged", "{}", r.text);
    assert_eq!(s["events"]["new"], 0);
    // Start, prompt, three edits, four commands and the end of the turn have the same ids
    // as from the hooks; the compaction and the session end are covered by time.
    assert_eq!(s["events"]["duplicate"], 10);
    assert_eq!(s["events"]["covered_by_live"], 2);
    assert_eq!(t.event_count("both-1").await, count);
    let after = t.entries("both-1").await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["facts"], before[0]["facts"]);
    assert_eq!(after[0]["facts"]["origin"], "live");
}

#[tokio::test]
async fn import_fills_what_live_capture_missed() {
    let t = TestApp::new().await;
    // The laptop could not reach the server for part of the session: only some events arrived, among
    // them a prompt without a prompt id.
    let all = live_session("both-2");
    let mut prompt = all[1].clone();
    prompt.as_object_mut().unwrap().remove("prompt_id");
    for input in [&all[0], &prompt, &all[2], &all[5]] {
        assert_eq!(t.hook(input).await.capture(), "recorded");
    }
    assert_eq!(t.event_count("both-2").await, 4);

    let file = transcript_of_live_session("both-2", now_ms() - 20_000);
    let r = t.import("", &file.lines).await;
    let s = &r.body["sessions"][0];
    assert_eq!(s["state"], "imported", "{}", r.text);
    // Same id: start, one edit, one command. Same text close in time: the prompt.
    assert_eq!(s["events"]["duplicate"], 3);
    assert_eq!(s["events"]["covered_by_live"], 1);
    // New: one edit, the notebook edit, three commands, the compaction, the stop, the end.
    assert_eq!(s["events"]["new"], 8);

    let e = &t.entries("both-2").await[0];
    let f = &e["facts"];
    assert_eq!(f["origin"], "mixed");
    assert_eq!(f["prompts"].as_array().unwrap().len(), 1);
    // (Ordered by time: what the hooks reported is stamped with its arrival, a little later
    // than the transcript's own times.)
    assert_eq!(
        f["files"],
        json!([
            {"path": "tests/lock.rs", "edits": 1, "via": "tool"},
            {"path": "notes/analysis.ipynb", "edits": 1, "via": "tool"},
            {"path": "src/auth.rs", "edits": 1, "via": "tool"}
        ])
    );
    assert_eq!(f["commands"].as_array().unwrap().len(), 4);
    assert_eq!(f["tests"].as_array().unwrap().len(), 2);
    assert_eq!(f["git"]["commits"], json!([{"sha": "1a2b3c4", "subject": "feat: 로그인 잠금"}]));
    assert_eq!(e["status"], "final");
}

#[tokio::test]
async fn subagent_transcripts_contribute_file_edits_only() {
    let t = TestApp::new().await;
    let main = past_session("old-s");
    t.import("", &main.lines).await;
    // `<session id>/subagents/agent-<id>.jsonl`: every line is a sidechain line of the
    // parent session.
    let mut sub = Transcript::new("old-s");
    sub.lines.clear();
    let a = ts("2026-12-05T18:25:00Z");
    sub.prompt(a, "sub-p", "하위 작업: 문서 정리");
    sub.edit(a + 5_000, "sub-p", "toolu_sub_e1", "Write", "/home/u/work/shop-api/docs/lock.md");
    sub.bash_ok(a + 9_000, "sub-p", "toolu_sub_b1", "ls docs", "lock.md");
    sub.turn_end(a + 12_000, "하위 작업 끝");
    let lines: Vec<String> = sub
        .lines
        .iter()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            v["isSidechain"] = json!(true);
            v["agentId"] = json!("a1b2c3");
            v.to_string()
        })
        .collect();
    let r = t.import("", &lines).await;
    let s = &r.body["sessions"][0];
    assert_eq!(s["events"]["new"], 1, "{}", r.text);
    assert_eq!(s["first_at"], Value::Null);
    let entries = t.entries("old-s").await;
    let files = entries[0]["facts"]["files"].to_string();
    assert!(files.contains("docs/lock.md"), "{files}");
    let all = format!("{} {}", entries[0]["facts"], entries[1]["facts"]);
    assert!(!all.contains("ls docs") && !all.contains("하위 작업"), "{all}");
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM session_event WHERE session_id = 'old-s' AND payload LIKE '%docs/lock.md%'")
            .fetch_one(&t.state.db.r)
            .await
            .unwrap();
    assert!(payload.contains("\"agent\":true"), "{payload}");
}

#[tokio::test]
async fn import_respects_a_project_switched_off_unless_forced_and_bypasses_the_policy() {
    let t = TestApp::new().await;
    t.ui(Method::PUT, "/api/v1/capture/projects/shop-api", Some(json!({"state": "off"})))
        .await;
    let file = past_session("old-off");
    let refused = t.import("", &file.lines).await;
    assert_eq!(refused.body["sessions"][0]["state"], "project_off");
    assert_eq!(refused.body["sessions"][0]["events"]["new"], 0);
    assert_eq!(t.event_count("old-off").await, 0);
    let forced = t.import("force=1", &file.lines).await;
    assert_eq!(forced.body["sessions"][0]["state"], "imported");
    assert_eq!(t.entries("old-off").await.len(), 2);
    // Forcing an import does not switch live capture back on.
    assert_eq!(
        t.hook(&hook_input(
            "old-off",
            "UserPromptSubmit",
            json!({"prompt_id": "q", "prompt": "여전히 꺼짐"})
        ))
        .await
        .capture(),
        "off"
    );

    // `approved_only` is about live capture: an import of a project not yet approved goes
    // through, and the project is listed as waiting.
    t.ui(Method::PUT, "/api/v1/capture/policy", Some(json!({"policy": "approved_only"})))
        .await;
    let mut other = past_session("old-pending");
    other.lines = other
        .lines
        .iter()
        .map(|l| l.replace("/home/u/work/shop-api", "/home/u/work/blog"))
        .collect();
    let r = t.import("", &other.lines).await;
    assert_eq!(r.body["sessions"][0]["state"], "imported", "{}", r.text);
    assert_eq!(r.body["sessions"][0]["project"], "blog");
    let capture = t.ui(Method::GET, "/api/v1/capture", None).await.body;
    let blog = capture["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "blog")
        .unwrap();
    assert_eq!(blog["state"], "pending");
    assert_eq!(
        t.hook_from(
            "/home/u/work/blog",
            &hook_input("new-blog", "SessionStart", json!({"source": "startup"}))
        )
        .await
        .capture(),
        "pending"
    );
}

#[tokio::test]
async fn upload_tickets_expire_and_open_nothing_but_the_import() {
    let t = TestApp::new().await;
    // No credentials, a wrong token, a cookie: refused.
    let file = past_session("old-t").lines.join("\n").into_bytes();
    assert_eq!(
        t.raw(Method::POST, IMPORT, &[], file.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        t.import_as("Bearer wt_wrong", "", file.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        t.import_as("Bearer wtimp_wrong", "", file.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    let with_cookie = t
        .raw(
            Method::POST,
            IMPORT,
            &[("cookie", t.cookie.as_str()), ("origin", &format!("http://{HOST}"))],
            file.clone(),
        )
        .await;
    assert_eq!(with_cookie.status, StatusCode::UNAUTHORIZED);
    assert_eq!(t.event_count("old-t").await, 0);

    // The MCP tool hands out a ticket and says where to send the file.
    let (text, is_error) = t.tool("create_import_ticket", json!({})).await;
    assert!(!is_error, "{text}");
    let info: Value = serde_json::from_str(&text).unwrap();
    let ticket = info["ticket"].as_str().unwrap();
    assert!(ticket.starts_with("wtimp_"));
    assert_eq!(info["upload_url"], format!("http://{HOST}{IMPORT}"));
    let ttl = ts(info["expires_at"].as_str().unwrap()) - now_ms();
    assert!((14 * 60_000..=15 * 60_000).contains(&ttl), "{ttl}");
    // Only a hash of it is kept.
    let stored: Vec<String> = sqlx::query_scalar("SELECT ticket_hash FROM import_ticket")
        .fetch_all(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].contains(ticket) && stored[0].len() == 64);

    // The ticket uploads (more than once)...
    let authz = format!("Bearer {ticket}");
    let ok = t.import_as(&authz, "", file.clone()).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
    assert_eq!(ok.body["sessions"][0]["state"], "imported");
    assert_eq!(
        t.import_as(&authz, "", file.clone()).await.body["sessions"][0]["state"],
        "unchanged"
    );
    // ...and opens nothing else.
    for (method, path) in [
        (Method::GET, "/api/v1/items"),
        (Method::GET, "/api/v1/capture"),
        (Method::GET, "/api/v1/journal/2026-12-05"),
        (Method::POST, HOOK),
        (Method::POST, "/api/v1/ingest/claude-code/sessions/old-t/narrative"),
        (Method::POST, "/api/v1/ingest/claude-code/sessions/old-t/events"),
        (Method::POST, "/mcp"),
    ] {
        let r = t
            .raw(
                method.clone(),
                path,
                &[("authorization", authz.as_str()), ("content-type", "application/json")],
                b"{}".to_vec(),
            )
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    // The uploaded session is tied to the token that asked for the ticket.
    let token_id: Option<i64> = sqlx::query_scalar("SELECT token_id FROM capture_session WHERE session_id = 'old-t'")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert!(token_id.is_some());

    // After fifteen minutes it is worth nothing.
    sqlx::query("UPDATE import_ticket SET expires_at = ?1")
        .bind(fmt_ts(now_ms() - 1_000))
        .execute(&t.state.db.w)
        .await
        .unwrap();
    let late = t.import_as(&authz, "", past_session("old-t2").lines.join("\n").into_bytes()).await;
    assert_eq!(late.status, StatusCode::UNAUTHORIZED);
    assert_eq!(t.event_count("old-t2").await, 0);
    // Creating the next ticket clears the expired one away.
    t.tool("create_import_ticket", json!({})).await;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM import_ticket")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(left, 1);
}

// ---------------------------------------------------------------------------------------
// Write-ups for finished sessions
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_write_up_for_an_imported_session_lands_on_the_day_of_the_work() {
    let t = TestApp::new().await;
    t.import("", &past_session("old-n").lines).await;
    let today = t.state.cfg.local_date(now_ms());

    // Through the MCP tool, with the old session's id.
    let (text, is_error) = t
        .tool(
            "journal_note",
            json!({"session_id": "old-n", "summary": "로그인 잠금 커밋", "done": ["잠금 처리 커밋"], "remaining": ["해제 화면"], "tags": ["인증"]}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert!(text.contains("2026-12-06") && text.contains("끝난 세션"), "{text}");
    let entries = t.entries("old-n").await;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["local_date"], "2026-12-06");
    assert_eq!(entries[1]["title"], "로그인 잠금 커밋");
    assert_eq!(entries[1]["facts"]["has_narrative"], true);
    assert_eq!(entries[1]["facts"]["origin"], "import");
    // Still a finished session, and its time is the time of the work.
    assert_eq!(entries[1]["status"], "final");
    assert_eq!(entries[1]["end_at"], "2026-12-05T19:21:00.001Z");
    assert_eq!(entries[0]["facts"]["has_narrative"], false);
    assert!(entries.iter().all(|e| e["local_date"] != today.as_str()));

    // Through REST, for one day of a session that spans several.
    let r = t
        .ui(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/old-n/narrative",
            Some(json!({"date": "2026-12-05", "summary": "로그인 5회 실패 시 잠금",
                        "done": ["handle_login 수정"], "decisions": [{"choice": "메모리 카운터", "reason": "단일 서버"}],
                        "tests_note": "cargo test auth 통과", "remaining": []})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["mode"], "finished");
    assert_eq!(r.body["local_date"], "2026-12-05");
    assert_eq!(r.body["accepted"], true);
    assert_eq!(r.body["entry_ids"].as_array().unwrap().len(), 2);
    let entries = t.entries("old-n").await;
    assert_eq!(entries[0]["title"], "로그인 5회 실패 시 잠금");
    let body = entries[0]["body_md"].as_str().unwrap();
    assert!(body.contains("## 최종 선택과 이유") && body.contains("메모리 카운터"), "{body}");
    assert_eq!(entries[1]["title"], "로그인 잠금 커밋");
    assert!(t.entries("old-n").await.iter().all(|e| e["local_date"] != today.as_str()));
    let all = t.ui(Method::GET, "/api/v1/items?kind=entry", None).await.body;
    assert_eq!(all["items"].as_array().unwrap().len(), 2);

    // Importing the file again keeps the write-ups.
    let again = t.import("", &past_session("old-n").lines).await;
    assert_eq!(again.body["sessions"][0]["state"], "unchanged");
    assert_eq!(t.entries("old-n").await[0]["title"], "로그인 5회 실패 시 잠금");

    // Errors of the REST form.
    let path = "/api/v1/ingest/claude-code/sessions/old-n/narrative";
    assert_eq!(
        t.ui(Method::POST, path, Some(json!({"done": ["요약 없음"]}))).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        t.ui(Method::POST, path, Some(json!({"summary": "x", "date": "2026-11-01"})))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        t.ui(Method::POST, path, Some(json!({"summary": "x", "date": "어제"}))).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let missing = t
        .ui(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/nobody/narrative",
            Some(json!({"summary": "x"})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(
        t.raw(Method::POST, path, &[], b"{}".to_vec()).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_write_up_for_a_session_in_progress_is_stamped_now() {
    let t = TestApp::new().await;
    for input in live_session("now-1").into_iter().take(4) {
        t.hook(&input).await;
    }
    let before = now_ms();
    let r = t
        .ui(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/now-1/narrative",
            Some(json!({"summary": "진행 중 정리"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["mode"], "live");
    assert!(ts(r.body["stamped_at"].as_str().unwrap()) >= before);
    assert_eq!(r.body["local_date"], t.state.cfg.local_date(now_ms()));
    let e = &t.entries("now-1").await[0];
    assert_eq!(e["status"], "live");
    assert_eq!(e["title"], "진행 중 정리");

    // Once the session has ended, a write-up goes just before its end and leaves it ended.
    t.hook(&hook_input("now-1", "SessionEnd", json!({"reason": "logout"}))).await;
    let r = t
        .ui(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/now-1/narrative",
            Some(json!({"summary": "끝난 뒤 정리"})),
        )
        .await;
    assert_eq!(r.body["mode"], "finished");
    let e = &t.entries("now-1").await[0];
    assert_eq!(e["status"], "final");
    assert_eq!(e["title"], "끝난 뒤 정리");
    assert_eq!(e["facts"]["end_reason"], "logout");
}

/// The desktop app's own summary of the work, sent by the plugin's PostToolUse hook, titles
/// the day instead of the chat text that asked for it; delivered prompts arrive sorted.
#[tokio::test]
async fn the_apps_summary_titles_the_day_and_delivered_prompts_arrive_sorted() {
    let t = TestApp::new().await;
    let s = "topic-1";
    t.hook(&hook_input(s, "SessionStart", json!({"source": "startup"}))).await;
    t.hook(&hook_input(
        s,
        "UserPromptSubmit",
        json!({"prompt_id": "p1", "prompt": "Task (from the session that started this one):\n검색 정렬 손봐줘 ㅎㅎ"}),
    ))
    .await;
    assert_eq!(t.entries(s).await[0]["title"], "검색 정렬 손봐줘 ㅎㅎ");
    let tool = |id: &str, name: &str, input: Value| {
        hook_input(
            s,
            "PostToolUse",
            json!({"tool_name": name, "tool_input": input, "tool_use_id": id, "tool_response": {}}),
        )
    };
    t.hook(&tool(
        "u1",
        "mcp__ccd_turn__update_plan",
        json!({"intro": "검색 정렬을 고칠게요.", "scope": "first_task", "items": []}),
    ))
    .await;
    assert_eq!(t.entries(s).await[0]["title"], "검색 정렬을 고칠게요");
    t.hook(&tool(
        "u2",
        "mcp__ccd_turn__wrap_up",
        json!({"recap": "검색 결과가 최신순으로 정렬되도록 고쳤어요. 테스트는 통과했어요."}),
    ))
    .await;
    let entry = &t.entries(s).await[0];
    assert_eq!(entry["title"], "검색 결과가 최신순으로 정렬되도록 고쳤어요");
    assert_eq!(entry["facts"]["prompts"][0]["text"], "검색 정렬 손봐줘 ㅎㅎ");
    assert_eq!(entry["facts"]["prompts"][0]["from"], json!({"kind": "handoff"}));
}

/// The hooks send every tool call; one the server keeps nothing of is answered at once and
/// changes nothing stored.
#[tokio::test]
async fn a_tool_call_that_maps_to_nothing_is_ignored_without_a_write() {
    let t = TestApp::new().await;
    let s = "every-tool-1";
    t.hook(&hook_input(s, "SessionStart", json!({"source": "startup"}))).await;
    t.hook(&hook_input(
        s,
        "UserPromptSubmit",
        json!({"prompt_id": "p1", "prompt": "로그인 코드 읽어줘"}),
    ))
    .await;
    let before = t.entries(s).await[0]["updated_at"].clone();
    let big = "x".repeat(300_000);
    let r = t
        .hook(&hook_input(
            s,
            "PostToolUse",
            json!({"tool_name": "Read", "tool_input": {"file_path": "/home/u/work/shop-api/src/auth.rs"}, "tool_use_id": "r1", "tool_response": {"file": {"content": big}}}),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers.get("x-worktrail-capture").unwrap(), "ignored");
    let r = t
        .hook(&hook_input(
            s,
            "PostToolUseFailure",
            json!({"tool_name": "WebFetch", "tool_input": {"url": "https://example.com"}, "tool_use_id": "w1", "error": "timeout"}),
        ))
        .await;
    assert_eq!(r.headers.get("x-worktrail-capture").unwrap(), "ignored");
    let entry = &t.entries(s).await[0];
    assert_eq!(entry["updated_at"], before);
    assert_eq!(entry["facts"]["files"], json!([]));
}
