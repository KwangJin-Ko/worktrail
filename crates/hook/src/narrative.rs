//! How the narrative layer of the journal gets written, and what the hooks say about it.
//!
//! Default (`narrative.mode = "manual"`): the owner asks in the session ("진행 내용 정리해서
//! 적어줘", "업무일지 작성해줘") or runs the `wrap` skill, and Claude calls `journal_note`.
//! The Stop hook prints nothing. So that Claude knows what such a request means, the
//! SessionStart hook adds a few lines of context ([`session_hint`]).
//!
//! Opt-in modes use the Stop hook, under this rule: ask when files were edited or tests
//! were run since the last `narrative` event (or since the session began), unless
//! - Claude is already continuing because of a stop hook (`stop_hook_active`),
//! - the last request in this session was less than `interval` ago, or
//! - the last narrative was written less than `interval` ago.
//!
//! So a session gets one request the first time there is work to describe, and after that
//! at most one per interval (30 minutes by default).
//!
//! `auto` (hooks reference, "Stop decision control"): the hook prints
//! `{"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": "<text>"}}`;
//! Claude keeps working and receives the text. The older form
//! `{"decision": "block", "reason": "<text>"}` is available as `narrative.mechanism =
//! "block"`. `nudge`: the hook prints `{"systemMessage": "<hint>"}`, which is shown to the
//! owner and does not continue the turn.

use crate::config::NarrativeMode;
use serde_json::{Value, json};
use workspace_core::{SessionEvent, event_kind};

/// Work recorded in a session, relative to its last narrative.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    /// File edits since the last narrative (all of them when there is none).
    pub edits: usize,
    /// Test runs since the last narrative.
    pub tests: usize,
    pub last_narrative_ms: Option<i64>,
    pub narratives: usize,
}

impl Activity {
    pub fn has_work(&self) -> bool {
        self.edits + self.tests > 0
    }
}

/// Count edits and test runs after the last narrative event.
pub fn scan(events: &[SessionEvent]) -> Activity {
    let mut a = Activity::default();
    for ev in events {
        match ev.kind.as_str() {
            event_kind::NARRATIVE => {
                a.narratives += 1;
                a.last_narrative_ms =
                    workspace_core::time::parse_ts(&ev.ts).or(a.last_narrative_ms);
                a.edits = 0;
                a.tests = 0;
            }
            event_kind::FILE_EDIT => a.edits += 1,
            event_kind::BASH if ev.payload.get("test").is_some_and(Value::is_object) => {
                a.tests += 1
            }
            event_kind::BASH_FAILED
                if ev
                    .payload
                    .get("is_test")
                    .and_then(Value::as_bool)
                    .unwrap_or(false) =>
            {
                a.tests += 1
            }
            _ => {}
        }
    }
    a
}

/// Decide whether this Stop should ask for (or hint at) a narrative.
pub fn should_request(
    mode: NarrativeMode,
    interval_minutes: u32,
    stop_hook_active: bool,
    activity: &Activity,
    last_request_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    if mode == NarrativeMode::Manual || stop_hook_active || !activity.has_work() {
        return false;
    }
    let interval_ms = i64::from(interval_minutes) * 60_000;
    let recent = |t: Option<i64>| t.is_some_and(|t| now_ms.saturating_sub(t) < interval_ms);
    !recent(last_request_ms) && !recent(activity.last_narrative_ms)
}

fn work_text(activity: &Activity) -> String {
    match (activity.edits, activity.tests) {
        (e, 0) => format!("파일 수정 {e}건"),
        (0, t) => format!("테스트 실행 {t}건"),
        (e, t) => format!("파일 수정 {e}건, 테스트 실행 {t}건"),
    }
}

/// Text handed to Claude in `auto` mode. Written as a statement of facts plus one concrete
/// request (the hooks reference advises against text that reads like a system command).
pub fn request_text(session_id: &str, activity: &Activity) -> String {
    let tool = crate::full_tool_name();
    let work = work_text(activity);
    if activity.narratives == 0 {
        format!(
            "kjko's workspace 업무일지: 이 세션에 {work}이 기록되었고 서술 기록은 아직 없습니다. \
             이 프로젝트의 주인은 kjko-workspace-journal 플러그인으로 작업 일지를 자동 작성하도록 설정해 두었습니다(narrative.mode=auto). \
             마치기 전에 `{tool}` 도구를 한 번 호출해 이번 작업을 기록해 주세요. \
             summary는 한 문장, done은 의미 있는 결과 단위로, decisions에는 최종 선택과 그 이유, \
             tests_note에는 테스트 결과, remaining에는 남은 일을 한국어로 적습니다. \
             마지막 한 단계가 아니라 이 세션에서 지금까지 한 작업 전체를 기준으로 씁니다. \
             session_id 인자에는 \"{session_id}\"를 넣습니다. 도구를 호출한 뒤에는 따로 설명을 덧붙이지 않아도 됩니다."
        )
    } else {
        format!(
            "kjko's workspace 업무일지: 마지막 서술 기록 이후 {work}이 새로 기록되었습니다. \
             마치기 전에 `{tool}` 도구를 한 번 더 호출해 일지를 갱신해 주세요. \
             summary와 remaining은 세션 전체 기준으로 다시 쓰고, done과 decisions에는 새로 생긴 것만 넣으면 됩니다(기존 항목과 합쳐집니다). \
             session_id 인자에는 \"{session_id}\"를 넣습니다. 도구를 호출한 뒤에는 따로 설명을 덧붙이지 않아도 됩니다."
        )
    }
}

/// Hint shown to the owner in `nudge` mode.
pub fn nudge_text(activity: &Activity) -> String {
    format!(
        "kjko's workspace: 이 세션에 {}이 기록되었지만 서술이 {}. \"진행 내용 정리해서 적어줘\" 라고 말하거나 `/{}:wrap` 으로 일지를 정리할 수 있습니다.",
        work_text(activity),
        if activity.narratives == 0 {
            "아직 없습니다"
        } else {
            "갱신되지 않았습니다"
        },
        crate::PLUGIN_NAME
    )
}

/// The JSON a Stop hook prints for a request. `None` when the mode produces no output.
pub fn hook_output(
    mode: NarrativeMode,
    mechanism: &str,
    session_id: &str,
    activity: &Activity,
) -> Option<Value> {
    match mode {
        NarrativeMode::Manual => None,
        NarrativeMode::Nudge => Some(json!({"systemMessage": nudge_text(activity)})),
        NarrativeMode::Auto => {
            let text = request_text(session_id, activity);
            Some(if mechanism.trim().eq_ignore_ascii_case("block") {
                json!({"decision": "block", "reason": text})
            } else {
                json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": text}})
            })
        }
    }
}

pub use workspace_core::journal_tool::REQUEST_EXAMPLES;

/// Context the SessionStart hook adds in an enabled project (the text is shared with the
/// server route; see `workspace_core::journal_tool::session_hint`). Only `auto` mode says
/// that the Stop hook asks too; `nudge` reaches the owner alone, so Claude is told the same
/// as in `manual`.
pub fn session_hint(mode: NarrativeMode, session_id: &str) -> String {
    workspace_core::journal_tool::session_hint(mode == NarrativeMode::Auto, session_id)
}

/// The JSON a SessionStart hook prints to add [`session_hint`] to Claude's context
/// (hooks reference, "SessionStart decision control").
pub fn session_start_output(mode: NarrativeMode, session_id: &str) -> Value {
    workspace_core::journal_tool::session_start_output(mode == NarrativeMode::Auto, session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_hint_explains_the_request_path() {
        let out = session_start_output(NarrativeMode::Manual, "sess-1");
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "SessionStart");
        let text = out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(text.contains("mcp__plugin_kjko-workspace-journal_journal__journal_note"));
        assert!(text.contains("\"sess-1\""));
        for phrase in REQUEST_EXAMPLES {
            assert!(text.contains(phrase), "{phrase}");
        }
        for field in ["summary", "done", "decisions", "tests_note", "remaining"] {
            assert!(text.contains(field), "{field}");
        }
        assert!(text.contains("요청이 없으면"));
        assert!(text.contains("작업 전체"));
        assert!(
            text.chars().count() < 2_000,
            "short enough to stay inline (the limit is 10,000 characters)"
        );
        // Nudge reaches only the owner, so Claude is told the same as in manual mode.
        assert_eq!(
            session_hint(NarrativeMode::Nudge, "s"),
            session_hint(NarrativeMode::Manual, "s")
        );
        // In auto mode the Stop hook also asks; the hint must not claim otherwise.
        let auto = session_hint(NarrativeMode::Auto, "s");
        assert!(auto.contains("Stop 훅이 요청할 때"));
        assert!(!auto.contains("요청할 때만"));
    }

    fn ev(kind: &str, minute: i64, payload: Value) -> SessionEvent {
        SessionEvent::new(kind, minute * 60_000, payload)
    }

    #[test]
    fn scan_counts_work_since_last_narrative() {
        let mut events = vec![
            ev(event_kind::PROMPT, 0, json!({"text": "x"})),
            ev(event_kind::BASH, 1, json!({"command": "ls", "test": null})),
        ];
        assert!(
            !scan(&events).has_work(),
            "prompts and plain commands are not work to describe"
        );

        events.push(ev(event_kind::FILE_EDIT, 2, json!({"path": "a.rs"})));
        events.push(ev(
            event_kind::BASH,
            3,
            json!({"command": "cargo test", "test": {"status": "passed"}}),
        ));
        events.push(ev(
            event_kind::BASH_FAILED,
            4,
            json!({"command": "cargo test", "is_test": true}),
        ));
        events.push(ev(
            event_kind::BASH_FAILED,
            4,
            json!({"command": "cargo build", "is_test": false}),
        ));
        let a = scan(&events);
        assert_eq!((a.edits, a.tests, a.narratives), (1, 2, 0));
        assert_eq!(a.last_narrative_ms, None);

        events.push(ev(event_kind::NARRATIVE, 5, json!({"summary": "s"})));
        let a = scan(&events);
        assert_eq!((a.edits, a.tests, a.narratives), (0, 0, 1));
        assert_eq!(a.last_narrative_ms, Some(5 * 60_000));

        events.push(ev(event_kind::FILE_EDIT, 6, json!({"path": "b.rs"})));
        let a = scan(&events);
        assert_eq!((a.edits, a.tests), (1, 0));
    }

    #[test]
    fn throttle_rule() {
        let min = 60_000i64;
        let work = Activity {
            edits: 2,
            tests: 1,
            ..Default::default()
        };
        let idle = Activity::default();
        let auto = NarrativeMode::Auto;

        // Nothing to describe, or written on request only (the default mode): never.
        assert!(!should_request(auto, 30, false, &idle, None, 100 * min));
        assert!(!should_request(
            NarrativeMode::Manual,
            30,
            false,
            &work,
            None,
            100 * min
        ));
        // First time with work: ask.
        assert!(should_request(auto, 30, false, &work, None, 100 * min));
        assert!(should_request(
            NarrativeMode::Nudge,
            30,
            false,
            &work,
            None,
            100 * min
        ));
        // Claude is already continuing because of a stop hook: never ask again in that turn.
        assert!(!should_request(auto, 30, true, &work, None, 100 * min));
        // Asked 10 minutes ago and still no narrative: wait.
        assert!(!should_request(
            auto,
            30,
            false,
            &work,
            Some(90 * min),
            100 * min
        ));
        // 30 minutes after the last request: ask again.
        assert!(should_request(
            auto,
            30,
            false,
            &work,
            Some(70 * min),
            100 * min
        ));
        assert!(!should_request(
            auto,
            30,
            false,
            &work,
            Some(70 * min + 1),
            100 * min
        ));

        // A narrative exists and new work arrived 5 minutes later: not yet.
        let after = Activity {
            edits: 1,
            tests: 0,
            last_narrative_ms: Some(95 * min),
            narratives: 1,
        };
        assert!(!should_request(
            auto,
            30,
            false,
            &after,
            Some(94 * min),
            100 * min
        ));
        // The same work 40 minutes after the narrative and the request: ask for an update.
        assert!(should_request(
            auto,
            30,
            false,
            &after,
            Some(94 * min),
            135 * min
        ));
        // A custom interval is honoured; zero means "every stop with new work".
        assert!(should_request(
            auto,
            5,
            false,
            &after,
            Some(94 * min),
            101 * min
        ));
        assert!(should_request(
            auto,
            0,
            false,
            &after,
            Some(100 * min),
            100 * min
        ));
    }

    #[test]
    fn output_shapes() {
        let a = Activity {
            edits: 3,
            tests: 2,
            ..Default::default()
        };
        let out = hook_output(NarrativeMode::Auto, "context", "sess-1", &a).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "Stop");
        let text = out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(text.contains("mcp__plugin_kjko-workspace-journal_journal__journal_note"));
        assert!(text.contains("\"sess-1\""));
        assert!(text.contains("파일 수정 3건, 테스트 실행 2건"));
        assert!(
            text.chars().count() < 10_000,
            "additionalContext is capped at 10,000 characters"
        );
        assert!(out.get("decision").is_none());

        let out = hook_output(NarrativeMode::Auto, "block", "sess-1", &a).unwrap();
        assert_eq!(out["decision"], "block");
        assert!(out["reason"].as_str().unwrap().contains("journal_note"));

        let out = hook_output(NarrativeMode::Nudge, "context", "sess-1", &a).unwrap();
        assert!(
            out["systemMessage"]
                .as_str()
                .unwrap()
                .contains("/kjko-workspace-journal:wrap")
        );
        assert!(out.get("hookSpecificOutput").is_none() && out.get("decision").is_none());

        assert!(hook_output(NarrativeMode::Manual, "context", "sess-1", &a).is_none());

        let update = Activity {
            edits: 1,
            narratives: 1,
            last_narrative_ms: Some(1),
            ..Default::default()
        };
        assert!(request_text("s", &update).contains("마지막 서술 기록 이후"));
    }
}
