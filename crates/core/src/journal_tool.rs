//! The `journal_note` tool and the words that tell Claude about it.
//!
//! Two MCP servers expose the same tool: the stdio server inside the native capture client
//! (`worktrail-hook mcp`, writes to the local outbox) and the server's own `/mcp`
//! endpoint (Streamable HTTP, writes straight to the database). This module holds what
//! must be identical in both: the names, the input schema, how arguments are cleaned into
//! the contract's `narrative` payload, the protocol revisions spoken, and the few lines of
//! context a SessionStart hook adds so that Claude knows what "일지 정리해줘" means.

use crate::model::{Decision, NarrativePayload};
use crate::redact::Redactor;
use crate::text::truncate_chars;
use serde_json::{Value, json};

/// Name of the plugin and of its MCP server entry; together they give the tool name
/// Claude Code exposes: `mcp__plugin_<plugin>_<server>__<tool>`. The native plugin and the
/// app plugin use the same names, so the hint, the skills and permission rules are the
/// same whichever one is installed.
pub const PLUGIN_NAME: &str = "worktrail-journal";
pub const MCP_SERVER_NAME: &str = "journal";
pub const MCP_TOOL_NAME: &str = "journal_note";

/// Full tool name as Claude sees it when the plugin is installed.
pub fn full_tool_name() -> String {
    format!("mcp__plugin_{PLUGIN_NAME}_{MCP_SERVER_NAME}__{MCP_TOOL_NAME}")
}

/// Name of the MCP server entry that `scripts/setup-remote.sh` writes on a computer the
/// plugin's settings do not reach (a machine opened over SSH): the tool is then
/// `mcp__<server>__<tool>`.
pub const DIRECT_SERVER_NAME: &str = "worktrail";

/// The tool as a hint names it: under either name, since the session may have the plugin's
/// server or the directly registered one.
pub fn tool_names_for_hint() -> String {
    format!(
        "`{MCP_TOOL_NAME}` 도구(플러그인의 연결이면 `{}`, 직접 등록한 연결이면 `mcp__{DIRECT_SERVER_NAME}__{MCP_TOOL_NAME}`)",
        full_tool_name()
    )
}

/// MCP protocol revisions with an `initialize` handshake that both servers can speak,
/// newest first. The tool surface used here (`tools/list`, `tools/call` with text content)
/// is the same in all of them.
pub const SUPPORTED_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The revision to answer an `initialize` request with: the client's when we speak it,
/// otherwise our newest.
pub fn negotiate_version(asked: &str) -> &'static str {
    SUPPORTED_VERSIONS
        .iter()
        .find(|v| **v == asked)
        .copied()
        .unwrap_or(SUPPORTED_VERSIONS[0])
}

const SUMMARY_MAX: usize = 500;
const ITEM_MAX: usize = 500;
const TESTS_NOTE_MAX: usize = 1000;
const MAX_ITEMS: usize = 40;
const MAX_TAGS: usize = 12;

/// What the owner may say to have the journal written. Shown to Claude (session hint, tool
/// and skill descriptions) and to the owner (help, README) in the same words.
pub const REQUEST_EXAMPLES: [&str; 4] = ["진행 내용 정리해서 적어줘", "업무일지 작성해줘", "오늘 작업 기록해줘", "일지 정리"];

pub fn quoted_examples() -> String {
    REQUEST_EXAMPLES.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", ")
}

/// Context a SessionStart hook adds in a recorded project. Statements of fact, as the
/// hooks reference asks for ("factual statements rather than imperative system
/// instructions"); far below its 10,000 character limit.
///
/// `stop_hook_asks`: the native client's opt-in `narrative.mode = auto`, where the Stop
/// hook also asks for a write-up. The server route never asks, so it passes `false`.
pub fn session_hint(stop_hook_asks: bool, session_id: &str) -> String {
    let tool = tool_names_for_hint();
    let examples = quoted_examples();
    let when = if stop_hook_asks {
        format!(
            "서술은 사용자가 {examples} 처럼 일지 작성을 요청할 때, 그리고 Stop 훅이 요청할 때 씁니다(narrative.mode=auto). \
             그 밖의 경우에는 이 도구를 호출하지 않습니다."
        )
    } else {
        format!(
            "서술은 사용자가 요청할 때만 씁니다. 사용자가 {examples} 처럼 일지 작성을 요청하면 그때 한 번 호출하고, \
             요청이 없으면 작업 단위가 끝나도 이 도구를 호출하지 않습니다."
        )
    };
    format!(
        "worktrail 업무일지: 이 프로젝트의 Claude Code 세션은 {PLUGIN_NAME} 플러그인이 업무일지로 기록합니다. \
         프롬프트, 수정한 파일, 실행한 명령, 테스트 결과, 커밋 같은 사실은 훅이 자동으로 남기므로 따로 할 일이 없습니다. \
         작업 서술(요약, 한 일, 최종 선택과 이유, 테스트, 남은 일)은 {tool}로 기록합니다. {when} \
         호출할 때는 마지막 한 단계가 아니라 이 세션에서 지금까지 한 작업 전체를 한국어로 정리합니다: \
         summary(한 문장), done(의미 있는 결과 단위), decisions(최종 선택과 이유), tests_note(테스트 결과), remaining(남은 일). \
         session_id 인자에는 \"{session_id}\"를 넣습니다."
    )
}

/// The JSON a SessionStart hook returns to add [`session_hint`] to Claude's context
/// (hooks reference, "SessionStart decision control").
pub fn session_start_output(stop_hook_asks: bool, session_id: &str) -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": "SessionStart",
        "additionalContext": session_hint(stop_hook_asks, session_id),
    }})
}

/// Definition of `journal_note` for `tools/list`. `session_id_required`: the HTTP server
/// is not told which Claude Code session is calling, so there the argument is required;
/// the stdio server can fall back on its environment.
pub fn journal_note_definition(description: &str, session_id_required: bool) -> Value {
    let string_list = |desc: &str| json!({"type": "array", "items": {"type": "string"}, "description": desc});
    let session_desc = if session_id_required {
        "기록할 Claude Code 세션 ID. 세션 시작 안내나 스킬이 알려 준 값을 그대로 넣는다."
    } else {
        "기록할 Claude Code 세션 ID. 세션 시작 안내, Stop 훅, 스킬이 알려 준 값을 그대로 넣는다. 모르면 생략한다."
    };
    let required = if session_id_required {
        json!(["summary", "session_id"])
    } else {
        json!(["summary"])
    };
    json!({
        "name": MCP_TOOL_NAME,
        "title": "worktrail 업무일지 서술 기록",
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {
                "summary": {"type": "string", "description": "이 세션에서 지금까지 한 작업을 한 문장으로. 일지 칸의 제목이 된다."},
                "done": string_list("한 일. 자잘한 단계가 아니라 의미 있는 결과 하나에 한 줄."),
                "decisions": {
                    "type": "array",
                    "description": "최종 선택과 그 이유.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "choice": {"type": "string", "description": "무엇을 골랐는가"},
                            "reason": {"type": "string", "description": "왜 그렇게 했는가"}
                        },
                        "required": ["choice", "reason"]
                    }
                },
                "tests_note": {"type": "string", "description": "테스트를 어떻게 돌렸고 결과가 어땠는지. 돌리지 않았으면 그렇게 적는다."},
                "remaining": string_list("남은 일, 다음에 이어서 할 것."),
                "tags": string_list("짧은 태그 몇 개 (예: 인증, 버그수정)."),
                "session_id": {"type": "string", "description": session_desc}
            },
            "required": required
        }
    })
}

/// A `tools/call` result with one text block.
pub fn text_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": is_error})
}

/// A list of strings from an argument that may be an array, a single string or absent.
fn string_list(args: &Value, key: &str, redactor: &Redactor) -> Vec<String> {
    let clean = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| truncate_chars(&redactor.redact(s), ITEM_MAX).into_owned())
    };
    match args.get(key) {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).filter_map(clean).take(MAX_ITEMS).collect(),
        Some(Value::String(s)) => clean(s).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Build the contract's narrative payload from the tool arguments (redacted, truncated).
pub fn narrative_from_args(args: &Value, redactor: &Redactor) -> Result<NarrativePayload, String> {
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("summary가 비어 있습니다")?;
    let clean = |s: &str| truncate_chars(&redactor.redact(s.trim()), ITEM_MAX).into_owned();
    let decisions = match args.get("decisions") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|d| match d {
                Value::Object(_) => {
                    let choice = d.get("choice").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
                    Some(Decision {
                        choice: clean(choice),
                        reason: d.get("reason").and_then(Value::as_str).map(clean).unwrap_or_default(),
                    })
                }
                Value::String(s) if !s.trim().is_empty() => Some(Decision {
                    choice: clean(s),
                    reason: String::new(),
                }),
                _ => None,
            })
            .take(MAX_ITEMS)
            .collect(),
        _ => Vec::new(),
    };
    let mut tags = string_list(args, "tags", redactor);
    tags.truncate(MAX_TAGS);
    Ok(NarrativePayload {
        summary: truncate_chars(&redactor.redact(summary), SUMMARY_MAX).into_owned(),
        done: string_list(args, "done", redactor),
        decisions,
        tests_note: args
            .get("tests_note")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(&redactor.redact(s), TESTS_NOTE_MAX).into_owned()),
        remaining: string_list(args, "remaining", redactor),
        tags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_hint_explains_the_request_path() {
        let out = session_start_output(false, "sess-1");
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert_eq!(out.as_object().unwrap().len(), 1, "nothing but the context");
        let text = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(text.contains("mcp__plugin_worktrail-journal_journal__journal_note"));
        assert!(text.contains("mcp__worktrail__journal_note"), "the directly registered server too");
        assert!(text.contains("\"sess-1\""));
        for phrase in REQUEST_EXAMPLES {
            assert!(text.contains(phrase), "{phrase}");
        }
        for field in ["summary", "done", "decisions", "tests_note", "remaining"] {
            assert!(text.contains(field), "{field}");
        }
        assert!(text.contains("요청할 때만"));
        assert!(text.chars().count() < 2000, "a few lines, not a manual");
        assert!(session_hint(true, "s").contains("Stop 훅이 요청할 때"));
    }

    #[test]
    fn definition_requires_the_session_id_only_over_http() {
        let http = journal_note_definition("d", true);
        assert_eq!(http["name"], "journal_note");
        assert_eq!(http["inputSchema"]["required"], json!(["summary", "session_id"]));
        let stdio = journal_note_definition("d", false);
        assert_eq!(stdio["inputSchema"]["required"], json!(["summary"]));
        for key in ["summary", "done", "decisions", "tests_note", "remaining", "tags", "session_id"] {
            assert!(http["inputSchema"]["properties"][key].is_object(), "{key}");
        }
    }

    #[test]
    fn versions_are_negotiated() {
        assert_eq!(negotiate_version("2025-06-18"), "2025-06-18");
        assert_eq!(negotiate_version("2024-11-05"), "2024-11-05");
        assert_eq!(
            negotiate_version("2026-07-28"),
            SUPPORTED_VERSIONS[0],
            "a revision we do not speak: offer our newest"
        );
        assert_eq!(negotiate_version(""), SUPPORTED_VERSIONS[0]);
    }

    #[test]
    fn narrative_arguments_are_cleaned() {
        let r = Redactor::new::<&str>(&[]).0;
        let p = narrative_from_args(
            &json!({
                "summary": "  로그인 잠금 추가. 토큰 sk-abcdefghijklmnopqrstuvwxyz012345  ",
                "done": ["잠금 로직", "", 3, "  테스트 추가 "],
                "decisions": [{"choice": "DB 카운터", "reason": "재시작에도 유지"}, "문자열 선택", {"reason": "선택 없음"}],
                "tests_note": " cargo test 통과 ",
                "remaining": "문서 갱신",
                "tags": ["인증"]
            }),
            &r,
        )
        .unwrap();
        assert!(p.summary.starts_with("로그인 잠금 추가.") && p.summary.contains("[REDACTED]"));
        assert_eq!(p.done, vec!["잠금 로직", "테스트 추가"]);
        assert_eq!(p.decisions.len(), 2);
        assert_eq!(p.decisions[1].choice, "문자열 선택");
        assert_eq!(p.tests_note.as_deref(), Some("cargo test 통과"));
        assert_eq!(p.remaining, vec!["문서 갱신"]);
        assert!(narrative_from_args(&json!({"summary": "  "}), &r).is_err());
        assert!(narrative_from_args(&json!({}), &r).is_err());
    }
}
