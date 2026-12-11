//! `kjko-workspace-hook render --today`: today's captured sessions as Markdown, from the local outbox
//! alone. It uses the same fold as the server (`workspace_core::fold_session`), so what it prints
//! is what the journal will show, and it works with no server at all (design milestone M1).

use crate::config::Config;
use crate::outbox::Outbox;
use crate::paths::Dirs;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use workspace_core::time::{local_date_of, parse_ts, tz_or_utc};
use workspace_core::{FoldConfig, FoldedEntry, fold_session};

struct Row {
    entry: FoldedEntry,
    pending_bytes: u64,
}

fn hhmm(ts: &str, tz: &TimeZone) -> String {
    match parse_ts(ts).and_then(|ms| Timestamp::from_millisecond(ms).ok()) {
        Some(t) => {
            let dt = t.to_zoned_datetime(tz.clone()).datetime();
            format!("{:02}:{:02}", dt.hour(), dt.minute())
        }
        None => "--:--".to_string(),
    }
}

/// Push body headings one level down so they nest under the entry heading.
fn demote_headings(body: &str) -> String {
    body.lines()
        .map(|l| {
            if l.starts_with("## ") {
                format!("#{l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn status_label(status: &str) -> &str {
    match status {
        "live" => "진행 중",
        "final" => "종료됨",
        "trivial" => "사소함",
        other => other,
    }
}

/// The journal date "now" falls on, with the configured time zone and day boundary.
pub fn today(cfg: &Config, now_ms: i64) -> String {
    local_date_of(now_ms, &tz_or_utc(&cfg.tz), cfg.day_boundary_hour)
}

/// Remove control characters (C0 except newline and tab, DEL, C1) from text that goes to
/// a terminal. Recorded prompts, commands and error lines can contain escape sequences
/// that would retitle the terminal or clear the screen when the day is printed.
fn strip_control(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Render one journal day. `date` is `YYYY-MM-DD`. The result is safe to print to a
/// terminal: control characters in recorded text are removed.
pub fn render_day(dirs: &Dirs, cfg: &Config, date: &str) -> String {
    strip_control(&render_day_raw(dirs, cfg, date))
}

fn render_day_raw(dirs: &Dirs, cfg: &Config, date: &str) -> String {
    let tz = tz_or_utc(&cfg.tz);
    let fold_cfg = FoldConfig {
        tz: tz.clone(),
        day_boundary_hour: cfg.day_boundary_hour,
    };
    let outbox = Outbox::new(dirs);
    let mut rows: Vec<Row> = Vec::new();
    for s in outbox.sessions() {
        let events = outbox.read_events(&s.session_id);
        for entry in fold_session(&s.session_id, &events, &fold_cfg) {
            if entry.local_date == date {
                rows.push(Row {
                    entry,
                    pending_bytes: s.pending_bytes(),
                });
            }
        }
    }
    rows.sort_by(|a, b| a.entry.start_at.cmp(&b.entry.start_at));

    let mut out = format!("# {date} 업무일지 (로컬 보관함)\n\n");
    if rows.is_empty() {
        out.push_str("이 날짜에 기록된 Claude Code 세션이 없습니다.\n");
        return out;
    }
    let minutes: i64 = rows.iter().map(|r| r.entry.facts.active_minutes).sum();
    let unsent = rows.iter().filter(|r| r.pending_bytes > 0).count();
    out.push_str(&format!("세션 {}개 · 활동 {}분", rows.len(), minutes));
    if unsent > 0 {
        out.push_str(&format!(" · 서버에 아직 안 보낸 세션 {unsent}개"));
    }
    out.push_str("\n\n");

    for Row {
        entry,
        pending_bytes,
    } in &rows
    {
        let f = &entry.facts;
        out.push_str(&format!(
            "## {}–{} · {} · {}\n\n",
            hhmm(&entry.start_at, &tz),
            hhmm(&entry.end_at, &tz),
            entry.project.as_deref().unwrap_or("프로젝트 없음"),
            entry.title
        ));
        let mut facts: Vec<String> = Vec::new();
        let mut line = format!(
            "상태: {} · 활동 {}분",
            status_label(&entry.status),
            f.active_minutes
        );
        if let Some(b) = &f.git.branch {
            line.push_str(&format!(" · 브랜치 `{b}`"));
        }
        if !f.has_narrative {
            line.push_str(" · 서술 없음");
        }
        facts.push(line);
        if !f.files.is_empty() {
            let shown: Vec<String> = f
                .files
                .iter()
                .take(8)
                .map(|x| {
                    if x.edits > 1 {
                        format!("`{}` ({}회)", x.path, x.edits)
                    } else {
                        format!("`{}`", x.path)
                    }
                })
                .collect();
            let more = f.files.len().saturating_sub(shown.len());
            facts.push(format!(
                "수정 파일 {}개: {}{}",
                f.files.len(),
                shown.join(", "),
                if more > 0 {
                    format!(" 외 {more}개")
                } else {
                    String::new()
                }
            ));
        }
        for t in f.tests.iter().rev().take(3).rev() {
            let status = match t.status.as_str() {
                "passed" => "통과",
                "failed" => "실패",
                _ => "알 수 없음",
            };
            facts.push(match &t.summary {
                Some(s) => format!("테스트 `{}`: {status} ({s})", t.cmd),
                None => format!("테스트 `{}`: {status}", t.cmd),
            });
        }
        if !f.commands.is_empty() {
            let failed = f.commands.iter().filter(|c| c.status == "failed").count();
            facts.push(if failed > 0 {
                format!("실행 명령 {}개 (실패 {failed}개)", f.commands.len())
            } else {
                format!("실행 명령 {}개", f.commands.len())
            });
        }
        for c in &f.git.commits {
            facts.push(format!("커밋 `{}` {}", c.sha, c.subject));
        }
        if !entry.tags.is_empty() {
            facts.push(format!("태그: {}", entry.tags.join(", ")));
        }
        facts.push(if *pending_bytes > 0 {
            "전송: 서버에 아직 안 보낸 내용이 있습니다".to_string()
        } else {
            "전송: 서버에 보냈습니다".to_string()
        });
        for line in facts {
            out.push_str(&format!("- {line}\n"));
        }
        out.push('\n');
        let body = demote_headings(entry.body_md.trim());
        if !body.is_empty() {
            out.push_str(&body);
            out.push_str("\n\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::testutil;
    use serde_json::json;
    use workspace_core::{SessionEvent, event_kind};

    #[test]
    fn renders_todays_sessions_from_the_outbox_only() {
        let dirs = testutil::dirs("render");
        let cfg = Config::default();
        // 2026-12-09 10:00 in Seoul.
        let t0 = workspace_core::time::parse_ts("2026-12-09T01:00:00Z").unwrap();
        let min = 60_000;
        let ob = Outbox::new(&dirs);
        ob.append(
            "s1",
            &[
                SessionEvent::new(event_kind::SESSION_START, t0, json!({"source": "startup", "project": "shop-api", "branch": "feat/login", "head_sha": "aaa"})),
                SessionEvent::new(event_kind::PROMPT, t0 + min, json!({"text": "로그인 잠금 추가"})),
                SessionEvent::new(event_kind::FILE_EDIT, t0 + 2 * min, json!({"tool": "Edit", "path": "src/auth.rs", "agent": false})),
                SessionEvent::new(event_kind::FILE_EDIT, t0 + 3 * min, json!({"tool": "Edit", "path": "src/auth.rs", "agent": false})),
                SessionEvent::new(event_kind::BASH, t0 + 4 * min, json!({"command": "cargo test", "description": null, "test": {"status": "passed", "summary": "test result: ok. 12 passed; 0 failed"}})),
                SessionEvent::new(event_kind::NARRATIVE, t0 + 5 * min, json!({"summary": "로그인 5회 실패 시 잠금", "done": ["잠금 카운터"], "decisions": [{"choice": "Redis", "reason": "TTL"}], "tests_note": null, "remaining": ["해제 화면"], "tags": ["인증"]})),
                SessionEvent::new(event_kind::STOP, t0 + 6 * min, json!({"last_assistant_message": "끝", "git_status": [], "commits": [], "head_sha": "aaa"})),
            ],
        )
        .unwrap();
        // A session of the previous day must not appear.
        ob.append(
            "s0",
            &[SessionEvent::new(
                event_kind::PROMPT,
                t0 - 26 * 60 * min,
                json!({"text": "어제 일"}),
            )],
        )
        .unwrap();

        assert_eq!(today(&cfg, t0), "2026-12-09");
        let md = render_day(&dirs, &cfg, "2026-12-09");
        assert!(md.starts_with("# 2026-12-09 업무일지"), "{md}");
        assert!(md.contains("세션 1개"), "{md}");
        assert!(
            md.contains("## 10:00–10:06 · shop-api · 로그인 5회 실패 시 잠금"),
            "{md}"
        );
        assert!(md.contains("`src/auth.rs` (2회)"));
        assert!(md.contains("테스트 `cargo test`: 통과 (test result: ok. 12 passed; 0 failed)"));
        assert!(md.contains("브랜치 `feat/login`"));
        assert!(
            md.contains("### 한 일")
                && md.contains("### 최종 선택과 이유")
                && md.contains("### 남은 일")
        );
        assert!(md.contains("서버에 아직 안 보낸"));
        assert!(!md.contains("어제 일"));
        assert!(!md.contains("서술 없음"));

        let empty = render_day(&dirs, &cfg, "2026-01-01");
        assert!(empty.contains("기록된 Claude Code 세션이 없습니다"));
    }

    #[test]
    fn recorded_escape_sequences_do_not_reach_the_terminal() {
        let dirs = testutil::dirs("render-control");
        let cfg = Config::default();
        let t0 = workspace_core::time::parse_ts("2026-12-09T01:00:00Z").unwrap();
        let ob = Outbox::new(&dirs);
        ob.append(
            "s1",
            &[
                SessionEvent::new(event_kind::SESSION_START, t0, json!({"project": "shop\u{1b}[2J-api"})),
                // Sets the terminal title, clears the screen, rings the bell, rewinds the line.
                SessionEvent::new(event_kind::PROMPT, t0 + 1000, json!({"text": "제목 \u{1b}]0;PWNED-TITLE\u{7} 바꾸기 \u{1b}[2J\r덮어쓰기 \u{9b}31m"})),
                SessionEvent::new(event_kind::FILE_EDIT, t0 + 2000, json!({"tool": "Edit", "path": "src/a\u{8}\u{8}b.rs"})),
                SessionEvent::new(event_kind::BASH, t0 + 3000, json!({"command": "printf '\u{1b}c'\tdone", "test": null})),
                SessionEvent::new(event_kind::PROMPT, t0 + 4000, json!({"text": "둘째 프롬프트"})),
            ],
        )
        .unwrap();
        let md = render_day(&dirs, &cfg, "2026-12-09");
        assert!(
            !md.chars().any(|c| c.is_control() && c != '\n' && c != '\t'),
            "{md:?}"
        );
        // The visible text is still there; only the control bytes are gone.
        assert!(
            md.contains("PWNED-TITLE") && md.contains("덮어쓰기"),
            "{md}"
        );
        assert!(md.contains("# 2026-12-09 업무일지") && md.contains('\n'));
    }
}
