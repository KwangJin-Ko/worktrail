//! `kjko-workspace-hook mcp`: a minimal stdio MCP server with one tool, `journal_note`.
//!
//! The tool only appends a `narrative` event to the outbox of the current session (design
//! 7.3); it works with the server down and the next Stop hook sends it.
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout, as the MCP stdio transport
//! specifies. Implemented by hand (about one screen) instead of pulling in an SDK and an
//! async runtime. Supported methods: `initialize`, `ping`, `tools/list`, `tools/call`;
//! notifications are accepted and ignored.
//!
//! Which session? The server process is started once and lives across `/clear`, so it
//! cannot simply remember one id. In order:
//! 1. the `session_id` argument, when it names a session with recorded events (the
//!    SessionStart hint, the Stop hook's request and the `wrap` skill pass the exact id);
//! 2. `CLAUDE_CODE_SESSION_ID` from the environment (set for stdio MCP servers; stale
//!    after `/clear`), when that session has events and has not ended;
//! 3. the most recently active, not paused session recorded for this project
//!    (`CLAUDE_PROJECT_DIR`) within the last 12 hours.

use crate::config::{Config, Projects};
use crate::outbox::{self, Outbox};
use crate::paths::Dirs;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
pub use workspace_core::journal_tool::narrative_from_args;
use workspace_core::journal_tool::{journal_note_definition, negotiate_version, text_result};
use workspace_core::redact::Redactor;
use workspace_core::{SessionEvent, event_kind};

const RECENT_SESSION_WINDOW: Duration = Duration::from_secs(12 * 3600);

pub struct McpEnv<'a> {
    pub dirs: &'a Dirs,
    /// `CLAUDE_PROJECT_DIR`, or the working directory of the server process.
    pub project_dir: Option<PathBuf>,
    /// `CLAUDE_CODE_SESSION_ID` at the time the server was started.
    pub env_session_id: Option<String>,
    pub now_ms: &'a dyn Fn() -> i64,
}

/// When to call the tool. The same wording serves every narrative mode: the default mode
/// has no Stop-hook request, so only the owner's request applies there.
const TOOL_DESCRIPTION: &str = "이번 Claude Code 세션의 작업을 kjko's workspace 업무일지에 서술로 남긴다. \
사용자가 일지 작성을 요청했을 때 한 번 호출한다 (예: \"진행 내용 정리해서 적어줘\", \"업무일지 작성해줘\", \"오늘 작업 기록해줘\", \"일지 정리\", 또는 wrap 스킬). \
Stop 훅이 이 도구 호출을 요청한 경우에도 호출한다. 그런 요청이 없으면 작업 단위가 끝나도 스스로 호출하지 않는다. \
마지막 한 단계가 아니라 이 세션에서 지금까지 한 작업 전체를 정리한다. \
수정 파일·실행 명령·테스트 결과 같은 사실은 훅이 따로 기록하므로 여기에는 사람이 읽을 요약과 판단을 한국어로 적는다. 비밀값(토큰, 비밀번호)은 적지 않는다. \
같은 세션에서 다시 호출하면 summary·tests_note·remaining은 새 값으로 바뀌고 done·decisions·tags는 기존 것에 더해진다.";

/// Server-level instructions returned by `initialize`.
const SERVER_INSTRUCTIONS: &str = "kjko's workspace 업무일지 기록 도구. 세션의 사실(프롬프트, 수정 파일, 명령, 테스트)은 훅이 자동으로 기록한다. \
사용자가 \"진행 내용 정리해서 적어줘\", \"업무일지 작성해줘\", \"오늘 작업 기록해줘\", \"일지 정리\"처럼 일지 작성을 요청하면 journal_note를 한 번 호출해 \
세션 전체의 요약·한 일·최종 선택과 이유·테스트·남은 일을 한국어로 남긴다. 사용자나 Stop 훅의 요청이 없으면 호출하지 않는다.";

fn tool_definition() -> Value {
    journal_note_definition(TOOL_DESCRIPTION, false)
}

/// How the target session was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Argument,
    Environment,
    RecentInProject,
}

/// Pick the session a `journal_note` call belongs to (see the module documentation).
pub fn resolve_session(env: &McpEnv, arg: Option<&str>) -> Result<(String, Via), String> {
    let dirs = env.dirs;
    let ob = Outbox::new(dirs);
    if let Some(id) = arg.map(str::trim).filter(|s| !s.is_empty())
        && ob.exists(id)
    {
        if outbox::is_paused(dirs, id) {
            return Err(
                "이 세션은 기록이 일시 중지되어 있습니다 (kjko-workspace-hook resume 으로 다시 켭니다)."
                    .into(),
            );
        }
        return Ok((id.to_string(), Via::Argument));
    }
    if let Some(id) = env.env_session_id.as_deref().filter(|s| !s.is_empty())
        && ob.exists(id)
        && !outbox::is_paused(dirs, id)
    {
        let ended = ob
            .read_events(id)
            .last()
            .is_some_and(|e| e.kind == event_kind::SESSION_END);
        if !ended {
            return Ok((id.to_string(), Via::Environment));
        }
    }
    let (projects, _) = Projects::load(dirs);
    let project = env
        .project_dir
        .as_deref()
        .and_then(|d| projects.find_resolving(d));
    let Some(project) = project else {
        return Err("이 프로젝트는 kjko's workspace 기록이 켜져 있지 않습니다. 프로젝트 폴더에서 `kjko-workspace-hook enable` 을 실행하면 기록을 시작합니다.".into());
    };
    let now = SystemTime::now();
    for s in ob.sessions() {
        let recent = s
            .modified
            .and_then(|m| now.duration_since(m).ok())
            .is_none_or(|age| age < RECENT_SESSION_WINDOW);
        if !recent {
            break; // sorted newest first
        }
        if outbox::is_paused(dirs, &s.session_id) {
            continue;
        }
        if ob
            .read_meta(&s.session_id)
            .is_some_and(|m| m.root == project.root)
        {
            return Ok((s.session_id, Via::RecentInProject));
        }
    }
    Err("이 프로젝트에서 기록 중인 세션을 찾지 못했습니다. 세션을 시작한 뒤에 kjko's workspace 기록을 켰다면 프롬프트를 한 번 보낸 다음 다시 호출하세요.".into())
}

fn call_journal_note(env: &McpEnv, args: &Value) -> Value {
    let dirs = env.dirs;
    let (cfg, _) = Config::load(dirs);
    let (redactor, _) = Redactor::new(&cfg.redact_patterns);
    let payload = match narrative_from_args(args, &redactor) {
        Ok(p) => p,
        Err(e) => return text_result(format!("기록하지 못했습니다: {e}"), true),
    };
    let arg_id = args.get("session_id").and_then(Value::as_str);
    let (session_id, via) = match resolve_session(env, arg_id) {
        Ok(r) => r,
        Err(e) => return text_result(format!("기록하지 못했습니다: {e}"), true),
    };
    let ev = SessionEvent::new(event_kind::NARRATIVE, (env.now_ms)(), &payload);
    if let Err(e) = Outbox::new(dirs).append(&session_id, &[ev]) {
        crate::log::log(dirs, "mcp", &format!("append failed for {session_id}: {e}"));
        return text_result(
            format!("기록하지 못했습니다: 로컬 보관함에 쓸 수 없습니다 ({e})"),
            true,
        );
    }
    let how = match via {
        Via::Argument => "",
        Via::Environment => " (세션: 환경 변수 기준)",
        Via::RecentInProject => " (세션: 이 프로젝트에서 가장 최근에 활동한 세션)",
    };
    text_result(
        format!(
            "업무일지에 서술을 기록했습니다{how}. 한 일 {}건, 선택 {}건, 남은 일 {}건. 서버에는 다음 Stop 때 전송됩니다.",
            payload.done.len(),
            payload.decisions.len(),
            payload.remaining.len()
        ),
        false,
    )
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Handle one JSON-RPC message. `None` for notifications and responses (nothing to send).
pub fn handle_message(env: &McpEnv, msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id").filter(|v| !v.is_null());
    let (Some(method), Some(id)) = (method, id) else {
        // A notification (no id), or a response to something we never asked.
        return None;
    };
    let params = msg.get("params").unwrap_or(&Value::Null);
    Some(match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = negotiate_version(asked);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": crate::PLUGIN_NAME, "title": "kjko's workspace 업무일지", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": SERVER_INSTRUCTIONS
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({"tools": [tool_definition()]})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if name == crate::MCP_TOOL_NAME {
                let args = params.get("arguments").unwrap_or(&Value::Null);
                rpc_result(id, call_journal_note(env, args))
            } else {
                rpc_error(id, -32602, &format!("unknown tool: {name}"))
            }
        }
        other => rpc_error(id, -32601, &format!("method not found: {other}")),
    })
}

/// Handle one input line: a JSON-RPC message or (older revisions) a batch array.
pub fn handle_line(env: &McpEnv, line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Array(batch)) => {
            let out: Vec<Value> = batch
                .iter()
                .filter_map(|m| handle_message(env, m))
                .collect();
            (!out.is_empty()).then_some(Value::Array(out))
        }
        Ok(msg) => handle_message(env, &msg),
        Err(_) => Some(rpc_error(&Value::Null, -32700, "parse error")),
    }
}

/// Serve until stdin closes. Lines are read as bytes: one that is not valid UTF-8 gets a
/// parse error like any other unreadable line, and the server keeps running (ending here
/// would take `journal_note` away for the rest of the Claude Code session).
pub fn serve(env: &McpEnv, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
    let mut line: Vec<u8> = Vec::with_capacity(4096);
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let resp = match std::str::from_utf8(&line) {
            Ok(text) => handle_line(env, text),
            Err(_) => Some(rpc_error(&Value::Null, -32700, "parse error")),
        };
        if let Some(resp) = resp {
            serde_json::to_writer(&mut output, &resp).map_err(std::io::Error::other)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::{SessionMeta, testutil};

    fn now() -> i64 {
        1_797_000_000_000
    }

    fn fixture(name: &str) -> (Dirs, PathBuf) {
        let base = testutil::scratch(name);
        let root = crate::paths::canonical(&{
            let r = base.join("proj");
            std::fs::create_dir_all(&r).unwrap();
            r
        });
        let dirs = Dirs::at(base.join("config"), base.join("state"));
        let mut p = Projects::default();
        p.enable(&root, "t");
        p.save(&dirs).unwrap();
        (dirs, root)
    }

    fn start_session(dirs: &Dirs, root: &std::path::Path, id: &str) {
        let ob = Outbox::new(dirs);
        ob.append(
            id,
            &[SessionEvent::new(
                event_kind::SESSION_START,
                now(),
                json!({"project": "proj"}),
            )],
        )
        .unwrap();
        ob.write_meta(&SessionMeta {
            session_id: id.into(),
            root: root.to_string_lossy().into(),
            project: "proj".into(),
            ..Default::default()
        })
        .unwrap();
    }

    #[test]
    fn handshake_list_and_call_over_stdio() {
        let (dirs, root) = fixture("mcp-stdio");
        start_session(&dirs, &root, "sess-1");
        let env = McpEnv {
            dirs: &dirs,
            project_dir: Some(root.clone()),
            env_session_id: None,
            now_ms: &now,
        };
        let input = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "2.1"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "journal_note", "arguments": {
                "summary": "로그인 5회 실패 시 계정 잠금 추가",
                "done": ["잠금 카운터 추가", "잠금 해제 타이머"],
                "decisions": [{"choice": "DB 컬럼 대신 Redis 카운터", "reason": "만료를 TTL로 처리할 수 있어서"}],
                "tests_note": "cargo test 12개 통과",
                "remaining": ["관리자 해제 화면"],
                "tags": ["인증"],
                "session_id": "sess-1"
            }}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        let mut out = Vec::new();
        serve(&env, input.as_bytes(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 5, "the notification gets no response");

        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
        assert!(lines[0]["result"]["capabilities"]["tools"].is_object());
        assert_eq!(
            lines[0]["result"]["serverInfo"]["name"],
            "kjko-workspace-journal"
        );

        let tool = &lines[1]["result"]["tools"][0];
        assert_eq!(tool["name"], "journal_note");
        let props = tool["inputSchema"]["properties"].as_object().unwrap();
        for field in [
            "summary",
            "done",
            "decisions",
            "tests_note",
            "remaining",
            "tags",
        ] {
            assert!(props.contains_key(field), "{field}");
        }
        assert_eq!(tool["inputSchema"]["required"], json!(["summary"]));

        assert_eq!(lines[2]["result"]["isError"], false);
        assert!(
            lines[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("기록했습니다")
        );
        assert_eq!(lines[3]["result"], json!({}));
        assert_eq!(lines[4]["error"]["code"], -32601);

        let events = Outbox::new(&dirs).read_events("sess-1");
        let narrative = events.last().unwrap();
        assert_eq!(narrative.kind, "narrative");
        assert_eq!(
            narrative.payload,
            json!({"summary": "로그인 5회 실패 시 계정 잠금 추가", "done": ["잠금 카운터 추가", "잠금 해제 타이머"],
                   "decisions": [{"choice": "DB 컬럼 대신 Redis 카운터", "reason": "만료를 TTL로 처리할 수 있어서"}],
                   "tests_note": "cargo test 12개 통과", "remaining": ["관리자 해제 화면"], "tags": ["인증"]})
        );
    }

    #[test]
    fn a_line_that_is_not_utf8_gets_a_parse_error_and_the_server_goes_on() {
        let (dirs, root) = fixture("mcp-bytes");
        start_session(&dirs, &root, "sess-1");
        let env = McpEnv {
            dirs: &dirs,
            project_dir: Some(root.clone()),
            env_session_id: None,
            now_ms: &now,
        };
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
        input.push(b'\n');
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"\xff\xfe\"}\n");
        input.extend_from_slice(b"not json at all\n\n");
        input.extend_from_slice(
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "journal_note", "arguments": {"summary": "깨진 줄 뒤에도 기록된다", "session_id": "sess-1"}}})
                .to_string()
                .as_bytes(),
        );
        // No newline after the last message: it is still handled.
        let mut out = Vec::new();
        serve(&env, input.as_slice(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["error"]["code"], -32700);
        assert_eq!(lines[2]["error"]["code"], -32700);
        assert_eq!(lines[3]["id"], 3);
        assert_eq!(lines[3]["result"]["isError"], false);
        let events = Outbox::new(&dirs).read_events("sess-1");
        assert_eq!(events.last().unwrap().kind, event_kind::NARRATIVE);
    }

    #[test]
    fn the_tool_is_described_as_written_on_request() {
        let (dirs, _root) = fixture("mcp-texts");
        let env = McpEnv {
            dirs: &dirs,
            project_dir: None,
            env_session_id: None,
            now_ms: &now,
        };
        let init = handle_message(
            &env,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        )
        .unwrap();
        let list = handle_message(
            &env,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .unwrap();
        let instructions = init["result"]["instructions"].as_str().unwrap();
        let description = list["result"]["tools"][0]["description"].as_str().unwrap();
        for text in [instructions, description] {
            // The words the owner uses are there, so the request finds the tool...
            for phrase in crate::narrative::REQUEST_EXAMPLES {
                assert!(text.contains(phrase), "{phrase}: {text}");
            }
            // ...and nothing tells Claude to write at the end of every piece of work.
            assert!(!text.contains("작업 단위가 끝나면 journal_note"));
            assert!(!text.contains("작업 단위가 끝났을 때"));
            assert!(text.contains("요청이 없으면"));
            assert!(text.contains("전체"));
        }
    }

    #[test]
    fn protocol_version_negotiation() {
        let (dirs, _root) = fixture("mcp-version");
        let env = McpEnv {
            dirs: &dirs,
            project_dir: None,
            env_session_id: None,
            now_ms: &now,
        };
        let ask = |v: &str| {
            let r = handle_line(&env, &json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": v}}).to_string()).unwrap();
            r["result"]["protocolVersion"].as_str().unwrap().to_string()
        };
        assert_eq!(ask("2024-11-05"), "2024-11-05");
        assert_eq!(ask("2025-11-25"), "2025-11-25");
        // A revision we do not know: answer with the newest one we do.
        assert_eq!(ask("2026-07-28"), "2025-11-25");
        assert_eq!(
            handle_line(&env, "{broken").unwrap()["error"]["code"],
            -32700
        );
        assert!(handle_line(&env, "   ").is_none());
        let bad_tool = handle_line(
            &env,
            &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "nope"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(bad_tool["error"]["code"], -32602);
    }

    #[test]
    fn session_resolution_order() {
        let (dirs, root) = fixture("mcp-resolve");
        let env_with = |env_id: Option<&str>, project: Option<PathBuf>| McpEnv {
            dirs: &dirs,
            project_dir: project,
            env_session_id: env_id.map(String::from),
            now_ms: &now,
        };
        // Nothing recorded yet.
        assert!(resolve_session(&env_with(None, Some(root.clone())), None).is_err());
        // A project that is not enabled.
        assert!(
            resolve_session(&env_with(None, Some(PathBuf::from("/not/enabled"))), None)
                .unwrap_err()
                .contains("kjko-workspace-hook enable")
        );

        start_session(&dirs, &root, "old");
        std::thread::sleep(Duration::from_millis(20));
        start_session(&dirs, &root, "new");

        // 1. An explicit, known id wins over everything.
        assert_eq!(
            resolve_session(&env_with(Some("new"), Some(root.clone())), Some("old")).unwrap(),
            ("old".into(), Via::Argument)
        );
        // An unknown explicit id falls through to the environment id.
        assert_eq!(
            resolve_session(&env_with(Some("old"), Some(root.clone())), Some("ghost")).unwrap(),
            ("old".into(), Via::Environment)
        );
        // 2. The environment id.
        assert_eq!(
            resolve_session(&env_with(Some("old"), Some(root.clone())), None).unwrap(),
            ("old".into(), Via::Environment)
        );
        // After /clear the environment id names a session that has ended: use the newest one.
        Outbox::new(&dirs)
            .append(
                "old",
                &[SessionEvent::new(
                    event_kind::SESSION_END,
                    now(),
                    json!({"reason": "clear"}),
                )],
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        Outbox::new(&dirs)
            .append(
                "new",
                &[SessionEvent::new(
                    event_kind::PROMPT,
                    now(),
                    json!({"text": "x"}),
                )],
            )
            .unwrap();
        assert_eq!(
            resolve_session(&env_with(Some("old"), Some(root.clone())), None).unwrap(),
            ("new".into(), Via::RecentInProject)
        );
        // 3. No environment id at all.
        assert_eq!(
            resolve_session(&env_with(None, Some(root.clone())), None).unwrap(),
            ("new".into(), Via::RecentInProject)
        );
        // A paused session is never chosen by the fallback, and refuses an explicit call.
        outbox::set_paused(&dirs, "new", true).unwrap();
        assert_eq!(
            resolve_session(&env_with(None, Some(root.clone())), None)
                .unwrap()
                .0,
            "old"
        );
        assert!(
            resolve_session(&env_with(None, Some(root.clone())), Some("new"))
                .unwrap_err()
                .contains("일시 중지")
        );
    }

    #[test]
    fn arguments_are_validated_redacted_and_tolerant() {
        let r = Redactor::new::<&str>(&[]).0;
        assert!(narrative_from_args(&json!({}), &r).is_err());
        assert!(narrative_from_args(&json!({"summary": "  "}), &r).is_err());
        let p = narrative_from_args(
            &json!({
                "summary": "배포 스크립트 수정, 토큰 ghp_abcdefghijklmnopqrstuvwxyz0123456789 사용",
                "done": "한 줄만 문자열로",
                "decisions": ["문자열 결정", {"choice": "A안", "reason": "빠름"}, {"reason": "choice 없음"}, 5],
                "remaining": [1, "실제 항목", ""],
                "tags": ["a", "b"],
                "tests_note": ""
            }),
            &r,
        )
        .unwrap();
        assert!(!p.summary.contains("ghp_abcdefghijklmnop"));
        assert_eq!(p.done, vec!["한 줄만 문자열로"]);
        assert_eq!(p.decisions.len(), 2);
        assert_eq!(p.decisions[0].choice, "문자열 결정");
        assert_eq!(p.decisions[1].reason, "빠름");
        assert_eq!(p.remaining, vec!["실제 항목"]);
        assert_eq!(p.tests_note, None);
    }

    #[test]
    fn call_without_a_session_reports_an_error_result() {
        let (dirs, root) = fixture("mcp-nosession");
        let env = McpEnv {
            dirs: &dirs,
            project_dir: Some(root),
            env_session_id: None,
            now_ms: &now,
        };
        let r = handle_line(
            &env,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "journal_note", "arguments": {"summary": "요약"}}}).to_string(),
        )
        .unwrap();
        assert_eq!(r["result"]["isError"], true);
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("기록하지 못했습니다")
        );
        assert!(Outbox::new(&dirs).sessions().is_empty());
    }
}
