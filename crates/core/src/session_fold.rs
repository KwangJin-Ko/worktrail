//! Deterministic fold: all events of one Claude Code session -> one journal entry per
//! journal day (`local_date`).
//!
//! The fold never looks at the clock or the database. Given the same events and the same
//! configuration it always produces the same entries, so old sessions can be re-folded
//! after the rendering changes.
//!
//! Rules (see `docs/api-v1.md`, "Ingest"):
//! - Events are ordered by `(ts, id)` and assigned to the journal day of their timestamp.
//! - A day gets an entry only if it has at least one activity event. `session_end` and
//!   unknown kinds are not activity.
//! - Active spans: consecutive activity events less than 5 minutes apart share a span.
//!   Every span is at least one minute long, unless the next span or the first event of
//!   the session's next journal day starts sooner.
//! - Several `narrative` events on one day: the last one wins for summary, tests note and
//!   remaining; done items, decisions and tags are unioned in order.
//! - Title: the first line of the write-up; or else what Claude said the day's work came to
//!   (`topic` events, see `day_topic`); or else the session's name (`session_title`, the last
//!   one wins); or else the day's first meaningful prompt ([`crate::prompt_topic`]); or else
//!   `<project> 세션`.
//! - Trivial: no file edit, no command, fewer than 2 prompts and no narrative. An entry the
//!   owner asked a write-up for is never hidden as trivial.
//! - Ended: a `session_end` ends the session until the next activity event. A session that
//!   is resumed under the same id is live again.

use crate::model::*;
use crate::prompt_topic::{title_prompt, unwrap_wake};
use crate::text::{first_line, nfc_string, truncate_chars};
use crate::time::{fmt_ts, local_date_of, parse_ts};
use jiff::tz::TimeZone;
use serde_json::Value;
use std::borrow::Cow;

/// A pause of this length (or longer) between two events starts a new active span.
pub const SPAN_GAP_MS: i64 = 5 * 60 * 1000;
/// Minimum length of an active span.
pub const MIN_SPAN_MS: i64 = 60 * 1000;

const TITLE_MAX: usize = 80;
const PROMPT_MAX: usize = 500;
const COMMAND_MAX: usize = 300;
const SUMMARY_FALLBACK_MAX: usize = 1200;
const MAX_PROMPTS: usize = 200;
const MAX_COMMANDS: usize = 300;
const MAX_FILES: usize = 500;
const MAX_TESTS: usize = 100;
const MAX_TESTS_IN_BODY: usize = 8;

/// Owner settings the fold depends on.
#[derive(Clone, Debug)]
pub struct FoldConfig {
    pub tz: TimeZone,
    pub day_boundary_hour: i8,
}

impl Default for FoldConfig {
    fn default() -> Self {
        FoldConfig {
            tz: crate::time::tz_or_utc("Asia/Seoul"),
            day_boundary_hour: 4,
        }
    }
}

/// One journal entry produced by the fold.
#[derive(Clone, Debug, PartialEq)]
pub struct FoldedEntry {
    pub session_id: String,
    pub local_date: String,
    /// `<session_id>#<local_date>`: the upsert key together with `source = claude_code`.
    pub source_ref: String,
    pub title: String,
    pub body_md: String,
    /// `live`, `final` or `trivial`.
    pub status: String,
    pub start_at: String,
    pub end_at: String,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub facts: Facts,
}

#[derive(Default)]
struct Narrative {
    summary: String,
    done: Vec<String>,
    decisions: Vec<(String, String)>,
    tests_note: Option<String>,
    remaining: Vec<String>,
    tags: Vec<String>,
}

#[derive(Default)]
struct Day {
    date: String,
    activity: Vec<i64>,
    prompts: Vec<PromptFact>,
    files: Vec<FileFact>,
    commands: Vec<CommandFact>,
    tests: Vec<TestFact>,
    commits: Vec<Commit>,
    end_sha: Option<String>,
    branch: Option<String>,
    last_assistant: Option<String>,
    /// Lines Claude wrote about the work, in order (`topic` events).
    topics: Vec<TopicPayload>,
    narrative: Option<Narrative>,
    has_edit: bool,
    has_command: bool,
    prompt_count: usize,
    /// Fact events (everything but narratives) that came from a transcript import / from
    /// live capture.
    imported_events: usize,
    live_events: usize,
}

fn s<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

fn owned(payload: &Value, key: &str) -> Option<String> {
    s(payload, key).map(nfc_string)
}

fn string_list(payload: &Value, key: &str) -> Vec<String> {
    payload
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(nfc_string)
                .collect()
        })
        .unwrap_or_default()
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn clean_tag(raw: &str) -> Option<String> {
    let t = nfc_string(raw.trim().trim_start_matches('#').trim());
    (!t.is_empty() && t.chars().count() <= 40).then_some(t)
}

/// Keep the last `max` elements.
fn keep_last<T>(v: &mut Vec<T>, max: usize) {
    if v.len() > max {
        v.drain(..v.len() - max);
    }
}

/// Fold all events of one session into entries, one per journal day, ordered by date.
pub fn fold_session(session_id: &str, events: &[SessionEvent], cfg: &FoldConfig) -> Vec<FoldedEntry> {
    // Order by (ts, id); events with an unreadable timestamp are skipped.
    let mut ordered: Vec<(i64, &SessionEvent)> = events.iter().filter_map(|e| parse_ts(&e.ts).map(|t| (t, e))).collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));

    let mut days: Vec<Day> = Vec::new();
    let mut project: Option<String> = None;
    let mut root_name: Option<String> = None;
    let mut branch: Option<String> = None;
    let mut session_start_sha: Option<String> = None;
    let mut session_title: Option<String> = None;
    let mut end_reason: Option<String> = None;
    let mut ended = false;

    for (ts, ev) in ordered {
        let p = &ev.payload;
        let kind = ev.kind.as_str();
        match kind {
            event_kind::SESSION_END => {
                ended = true;
                end_reason = owned(p, "reason").or(end_reason);
                continue;
            }
            // The session's name is not activity: it opens no day and resumes nothing.
            event_kind::SESSION_TITLE => {
                if let Some(t) = s(p, "title") {
                    session_title = Some(one_line(&nfc_string(t))).filter(|t| !t.is_empty());
                }
                continue;
            }
            event_kind::SESSION_START
            | event_kind::PROMPT
            | event_kind::FILE_EDIT
            | event_kind::BASH
            | event_kind::BASH_FAILED
            | event_kind::COMPACT
            | event_kind::STOP
            | event_kind::TOPIC
            | event_kind::NARRATIVE => {}
            // Unknown kinds are kept in the event store but do not shape the entry.
            _ => continue,
        }
        // Activity after a `session_end`: the session was resumed under the same id. A
        // write-up attached to a finished session is not activity.
        if ended && kind != event_kind::NARRATIVE {
            ended = false;
            end_reason = None;
        }

        let date = local_date_of(ts, &cfg.tz, cfg.day_boundary_hour);
        if days.last().map(|d| d.date != date).unwrap_or(true) {
            days.push(Day {
                date,
                branch: branch.clone(),
                ..Default::default()
            });
        }
        let day = days.last_mut().expect("day was just pushed");
        day.activity.push(ts);
        if kind != event_kind::NARRATIVE {
            if p.get("imported").and_then(Value::as_bool).unwrap_or(false) {
                day.imported_events += 1;
            } else {
                day.live_events += 1;
            }
        }
        let ts_str = fmt_ts(ts);

        match kind {
            event_kind::SESSION_START => {
                if project.is_none() {
                    project = owned(p, "project");
                }
                if root_name.is_none() {
                    root_name = owned(p, "git_root_name");
                }
                if let Some(b) = owned(p, "branch") {
                    branch = Some(b.clone());
                    day.branch = Some(b);
                }
                if session_start_sha.is_none() {
                    session_start_sha = owned(p, "head_sha");
                }
            }
            event_kind::TOPIC => {
                if let Ok(t) = serde_json::from_value::<TopicPayload>(p.clone())
                    && !t.text.trim().is_empty()
                {
                    day.topics.push(t);
                }
            }
            event_kind::PROMPT => {
                day.prompt_count += 1;
                if let Some(text) = s(p, "text") {
                    let (text, from) = prompt_and_sender(text, p.get("from"));
                    day.prompts.push(PromptFact {
                        ts: ts_str,
                        text: truncate_chars(&nfc_string(&text), PROMPT_MAX).into_owned(),
                        from,
                    });
                }
            }
            event_kind::FILE_EDIT => {
                day.has_edit = true;
                if let Some(path) = owned(p, "path") {
                    match day.files.iter_mut().find(|f| f.path == path) {
                        Some(f) => {
                            f.edits += 1;
                            f.via = "tool".into();
                        }
                        None => day.files.push(FileFact {
                            path,
                            edits: 1,
                            via: "tool".into(),
                        }),
                    }
                }
            }
            event_kind::BASH => {
                day.has_command = true;
                let cmd = truncate_chars(s(p, "command").unwrap_or(""), COMMAND_MAX).into_owned();
                if let Some(test) = p.get("test").filter(|t| t.is_object()) {
                    let status = match s(test, "status") {
                        Some("passed") => "passed",
                        Some("failed") => "failed",
                        _ => "unknown",
                    };
                    day.tests.push(TestFact {
                        ts: ts_str.clone(),
                        cmd: cmd.clone(),
                        status: status.into(),
                        summary: owned(test, "summary"),
                    });
                }
                day.commands.push(CommandFact {
                    ts: ts_str,
                    cmd,
                    desc: owned(p, "description"),
                    status: "ok".into(),
                });
                // The raw hook route has no `git log`: it reports the commits a command
                // printed, and the branch git named there.
                if let Some(b) = owned(p, "branch") {
                    branch = Some(b.clone());
                    day.branch = Some(b);
                }
                for c in p.get("commits").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(sha) = owned(c, "sha") {
                        if !day.commits.iter().any(|x| x.sha == sha) {
                            day.commits.push(Commit {
                                sha: sha.clone(),
                                subject: owned(c, "subject").unwrap_or_default(),
                            });
                        }
                        day.end_sha = Some(sha);
                    }
                }
            }
            event_kind::BASH_FAILED => {
                day.has_command = true;
                let cmd = truncate_chars(s(p, "command").unwrap_or(""), COMMAND_MAX).into_owned();
                let exit = p.get("exit_code").and_then(Value::as_i64);
                let first = owned(p, "error_first_line");
                let desc = match (exit, first) {
                    (Some(code), Some(line)) => Some(format!("exit {code}: {line}")),
                    (Some(code), None) => Some(format!("exit {code}")),
                    (None, line) => line,
                };
                if p.get("is_test").and_then(Value::as_bool).unwrap_or(false) {
                    day.tests.push(TestFact {
                        ts: ts_str.clone(),
                        cmd: cmd.clone(),
                        status: "failed".into(),
                        summary: desc.clone(),
                    });
                }
                day.commands.push(CommandFact {
                    ts: ts_str,
                    cmd,
                    desc,
                    status: "failed".into(),
                });
            }
            event_kind::STOP => {
                if let Some(msg) = owned(p, "last_assistant_message") {
                    day.last_assistant = Some(msg);
                }
                if let Some(sha) = owned(p, "head_sha") {
                    day.end_sha = Some(sha);
                }
                for c in p.get("commits").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(sha) = owned(c, "sha")
                        && !day.commits.iter().any(|x| x.sha == sha)
                    {
                        day.commits.push(Commit {
                            sha,
                            subject: owned(c, "subject").unwrap_or_default(),
                        });
                    }
                }
                for g in p.get("git_status").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(path) = owned(g, "path")
                        && !day.files.iter().any(|f| f.path == path)
                    {
                        day.files.push(FileFact {
                            path,
                            edits: 0,
                            via: "git".into(),
                        });
                    }
                }
            }
            event_kind::NARRATIVE => {
                let n = day.narrative.get_or_insert_with(Narrative::default);
                if let Some(summary) = owned(p, "summary") {
                    n.summary = summary;
                }
                for d in string_list(p, "done") {
                    push_unique(&mut n.done, d);
                }
                for d in p.get("decisions").and_then(Value::as_array).into_iter().flatten() {
                    // Accept both {choice, reason} objects and plain strings.
                    let pair = match d {
                        Value::String(text) if !text.trim().is_empty() => Some((nfc_string(text.trim()), String::new())),
                        Value::Object(_) => owned(d, "choice").map(|c| (c, owned(d, "reason").unwrap_or_default())),
                        _ => None,
                    };
                    if let Some(pair) = pair
                        && !n.decisions.contains(&pair)
                    {
                        n.decisions.push(pair);
                    }
                }
                if let Some(note) = owned(p, "tests_note") {
                    n.tests_note = Some(note);
                }
                if p.get("remaining").is_some() {
                    n.remaining = string_list(p, "remaining");
                }
                for t in string_list(p, "tags") {
                    if let Some(t) = clean_tag(&t) {
                        push_unique(&mut n.tags, t);
                    }
                }
            }
            _ => {}
        }
    }

    let project = project.or_else(|| root_name.clone());
    let day_count = days.len();
    let mut prev_end_sha = session_start_sha;
    let mut out = Vec::with_capacity(day_count);
    // First activity of each day: the last span of the day before must not run past it.
    let first_activity: Vec<i64> = days.iter().map(|d| d.activity.iter().copied().min().unwrap_or(i64::MAX)).collect();

    for (idx, mut day) in days.into_iter().enumerate() {
        let is_last = idx + 1 == day_count;
        let next_day_start = first_activity.get(idx + 1).copied().unwrap_or(i64::MAX);
        let spans = active_spans(&mut day.activity, next_day_start);
        let active_ms: i64 = spans.iter().map(|(a, b)| b - a).sum();
        let active_minutes = if spans.is_empty() {
            0
        } else {
            ((active_ms + 30_000) / 60_000).max(1)
        };
        let start_at = fmt_ts(spans.first().map(|s| s.0).unwrap_or(0));
        let end_at = fmt_ts(spans.last().map(|s| s.1).unwrap_or(0));

        keep_last(&mut day.prompts, MAX_PROMPTS);
        keep_last(&mut day.commands, MAX_COMMANDS);
        keep_last(&mut day.tests, MAX_TESTS);
        day.files.truncate(MAX_FILES);

        let start_sha = prev_end_sha.clone();
        let end_sha = day.end_sha.clone().or_else(|| start_sha.clone());
        prev_end_sha = end_sha.clone();

        let has_narrative = day
            .narrative
            .as_ref()
            .map(|n| !n.summary.is_empty() || !n.done.is_empty())
            .unwrap_or(false);
        let trivial = !has_narrative && !day.has_edit && !day.has_command && day.prompt_count < 2;
        let status = if trivial {
            "trivial"
        } else if ended || !is_last {
            "final"
        } else {
            "live"
        };

        let title = entry_title(
            day.narrative.as_ref(),
            session_title.as_deref(),
            idx,
            &day.topics,
            &day.prompts,
            project.as_deref(),
        );
        let body_md = render_body(day.narrative.as_ref(), day.last_assistant.as_deref(), &day.tests);
        let tags = day.narrative.as_ref().map(|n| n.tags.clone()).unwrap_or_default();

        let facts = Facts {
            session_id: session_id.to_string(),
            project: project.clone(),
            git: GitFacts {
                root_name: root_name.clone(),
                branch: day.branch.clone(),
                start_sha,
                end_sha,
                commits: day.commits,
            },
            active_spans: spans.iter().map(|(a, b)| (fmt_ts(*a), fmt_ts(*b))).collect(),
            active_minutes,
            prompts: day.prompts,
            files: day.files,
            commands: day.commands,
            tests: day.tests,
            end_reason: if is_last { end_reason.clone() } else { None },
            has_narrative,
            origin: match (day.imported_events, day.live_events) {
                (0, _) => "live",
                (_, 0) => "import",
                _ => "mixed",
            }
            .to_string(),
        };

        out.push(FoldedEntry {
            session_id: session_id.to_string(),
            source_ref: format!("{session_id}#{}", day.date),
            local_date: day.date,
            title,
            body_md,
            status: status.to_string(),
            start_at,
            end_at,
            project: project.clone(),
            tags,
            facts,
        });
    }
    out
}

/// Group sorted activity timestamps into spans (epoch milliseconds). `not_after` is the
/// first activity of the session's next journal day (`i64::MAX` when there is none).
fn active_spans(activity: &mut [i64], not_after: i64) -> Vec<(i64, i64)> {
    activity.sort_unstable();
    let mut spans: Vec<(i64, i64)> = Vec::new();
    for &t in activity.iter() {
        match spans.last_mut() {
            Some(last) if t - last.1 < SPAN_GAP_MS => last.1 = t,
            _ => spans.push((t, t)),
        }
    }
    // Give every span a minimum length without running into the next one.
    for i in 0..spans.len() {
        if spans[i].1 - spans[i].0 < MIN_SPAN_MS {
            let wanted = spans[i].0 + MIN_SPAN_MS;
            let limit = spans.get(i + 1).map(|n| n.0).unwrap_or(not_after);
            spans[i].1 = wanted.min(limit).max(spans[i].1);
        }
    }
    spans
}

/// A title of at most `TITLE_MAX` characters, the ellipsis of a cut line included.
fn title_from(line: &str) -> String {
    if line.chars().count() <= TITLE_MAX {
        line.to_string()
    } else {
        truncate_chars(line, TITLE_MAX - 1).into_owned()
    }
}

/// What a stored prompt says and who delivered it. Prompts stored before the capture told
/// delivered messages apart carry their wrapping in the text: it is read here.
fn prompt_and_sender<'a>(text: &'a str, from: Option<&Value>) -> (Cow<'a, str>, Option<PromptFrom>) {
    if let Some(from) = from
        .and_then(|f| serde_json::from_value::<PromptFrom>(f.clone()).ok())
        .filter(|f| !f.kind.is_empty())
    {
        return (Cow::Borrowed(text), Some(from));
    }
    let text = unwrap_wake(text);
    match crate::delivered_message::read(&text) {
        Some(d) => {
            let from = d.from();
            (Cow::Owned(d.text), Some(from))
        }
        None => (text, None),
    }
}

/// The first non-empty line with its whitespace collapsed.
fn one_line(text: &str) -> String {
    first_line(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `day_index` is the position of the day among the session's journal days (0 = first).
fn entry_title(
    narrative: Option<&Narrative>,
    session_title: Option<&str>,
    _day_index: usize,
    topics: &[TopicPayload],
    prompts: &[PromptFact],
    project: Option<&str>,
) -> String {
    if let Some(n) = narrative {
        let line = first_line(&n.summary);
        if !line.is_empty() {
            return title_from(line);
        }
    }
    // What Claude said the day's work came to, in its own words for the person: a summary,
    // not the chat text that asked for it.
    if let Some(topic) = day_topic(topics) {
        return title_from(&topic);
    }
    // A named session shows its name on every day it went on: the name is what the owner
    // tells sessions apart by (what was asked is in the entry itself).
    if let Some(name) = session_title {
        return title_from(name);
    }
    let texts = prompts.iter().filter(|p| p.may_title()).map(|p| p.text.as_str());
    if let Some(p) = title_prompt(texts) {
        return title_from(&p);
    }
    match project {
        Some(p) => format!("{p} 세션"),
        None => "세션".to_string(),
    }
}

/// The line that says what a day's work was about, from the lines Claude wrote for the
/// person (`topic` events, in order): the first sentence of the first turn summary after the
/// day's first task began (a plan whose scope is a first or new task), else of the day's
/// first summary; else the first chapter name; else the sentence that opened that task's
/// plan. `None` when the day has none of them (a session outside the desktop app).
fn day_topic(topics: &[TopicPayload]) -> Option<String> {
    let task_start = topics
        .iter()
        .position(|t| t.kind == "plan" && matches!(t.scope.as_deref(), Some("first_task" | "new_task")));
    let line = |kind: &str, from: usize| {
        topics[from..]
            .iter()
            .filter(|t| t.kind == kind)
            .map(|t| first_sentence(&t.text))
            .find(|l| !l.is_empty())
    };
    line("recap", task_start.unwrap_or(0))
        .or_else(|| line("recap", 0))
        .or_else(|| line("chapter", 0))
        .or_else(|| line("plan", task_start.unwrap_or(0)))
}

/// The first sentence of `text` on one line: up to a `.`, `!`, `?` or `:` followed by a
/// space or the end (so `13.2` and `a.rs` stay whole), without that mark.
fn first_sentence(text: &str) -> String {
    let flat = one_line(&text.replace('\n', " "));
    let chars: Vec<(usize, char)> = flat.char_indices().collect();
    let mut end = flat.len();
    for (i, (at, c)) in chars.iter().enumerate() {
        let next_blank = chars.get(i + 1).is_none_or(|(_, n)| n.is_whitespace());
        if matches!(c, '.' | '!' | '?' | ':' | '。') && next_blank && *at > 0 {
            end = *at;
            break;
        }
    }
    flat[..end].trim().to_string()
}

/// Assistant text goes under our own `## 요약` heading, so its headings are turned into bold
/// lines to keep the section structure of the entry intact.
fn demote_headings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            out.push_str("**");
            out.push_str(trimmed[hashes..].trim());
            out.push_str("**");
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn test_status_ko(status: &str) -> &'static str {
    match status {
        "passed" => "통과",
        "failed" => "실패",
        _ => "알 수 없음",
    }
}

fn inline_code(cmd: &str) -> String {
    let one_line = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("`{}`", one_line.replace('`', "'"))
}

fn render_body(narrative: Option<&Narrative>, last_assistant: Option<&str>, tests: &[TestFact]) -> String {
    let mut sections: Vec<(&str, String)> = Vec::new();

    let summary = match narrative.map(|n| n.summary.trim()).filter(|s| !s.is_empty()) {
        Some(sum) => sum.to_string(),
        None => last_assistant
            .map(|m| demote_headings(&truncate_chars(m.trim(), SUMMARY_FALLBACK_MAX)))
            .unwrap_or_default(),
    };
    if !summary.is_empty() {
        sections.push(("요약", summary));
    }

    if let Some(n) = narrative {
        if !n.done.is_empty() {
            sections.push(("한 일", bullet_list(n.done.iter().map(String::as_str))));
        }
        if !n.decisions.is_empty() {
            let lines: Vec<String> = n
                .decisions
                .iter()
                .map(|(choice, reason)| {
                    if reason.is_empty() {
                        format!("**{choice}**")
                    } else {
                        format!("**{choice}** — {reason}")
                    }
                })
                .collect();
            sections.push(("최종 선택과 이유", bullet_list(lines.iter().map(String::as_str))));
        }
    }

    let mut test_text = String::new();
    if let Some(note) = narrative.and_then(|n| n.tests_note.as_deref()) {
        test_text.push_str(note.trim());
    }
    // Latest result per distinct command, newest last.
    let mut latest: Vec<&TestFact> = Vec::new();
    for t in tests {
        latest.retain(|x| x.cmd != t.cmd);
        latest.push(t);
    }
    let skip = latest.len().saturating_sub(MAX_TESTS_IN_BODY);
    let lines: Vec<String> = latest[skip..]
        .iter()
        .map(|t| match t.summary.as_deref().filter(|s| !s.is_empty()) {
            Some(sum) => format!("{} — {} ({})", inline_code(&t.cmd), test_status_ko(&t.status), first_line(sum)),
            None => format!("{} — {}", inline_code(&t.cmd), test_status_ko(&t.status)),
        })
        .collect();
    if !lines.is_empty() {
        if !test_text.is_empty() {
            test_text.push_str("\n\n");
        }
        test_text.push_str(&bullet_list(lines.iter().map(String::as_str)));
    }
    if !test_text.is_empty() {
        sections.push(("테스트", test_text));
    }

    if let Some(n) = narrative
        && !n.remaining.is_empty()
    {
        sections.push(("남은 일", bullet_list(n.remaining.iter().map(String::as_str))));
    }

    let mut body = String::new();
    for (heading, content) in sections {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str("## ");
        body.push_str(heading);
        body.push_str("\n\n");
        body.push_str(&content);
    }
    if !body.is_empty() {
        body.push('\n');
    }
    body
}

fn bullet_list<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for item in items {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("- ");
        // Keep multi-line items inside the same bullet.
        out.push_str(&item.trim().replace('\n', "\n  "));
    }
    out
}

/// Text that makes an entry findable beyond its title and body: project, branch, edited
/// file paths, commit subjects and test commands. The server adds tag names.
pub fn facts_search_text(facts: &Facts) -> String {
    let mut out = String::new();
    let mut push = |s: &str| {
        if !s.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(s);
        }
    };
    if let Some(b) = &facts.git.branch {
        push(b);
    }
    for f in &facts.files {
        push(&f.path);
    }
    for c in &facts.git.commits {
        push(&c.subject);
    }
    let mut seen: Vec<&str> = Vec::new();
    for t in &facts.tests {
        if !seen.contains(&t.cmd.as_str()) {
            seen.push(&t.cmd);
            push(&t.cmd);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(id: &str, ts: &str, kind: &str, payload: Value) -> SessionEvent {
        SessionEvent {
            id: id.into(),
            ts: ts.into(),
            kind: kind.into(),
            payload,
        }
    }

    fn cfg() -> FoldConfig {
        FoldConfig::default()
    }

    /// A realistic session on 2026-12-09 (Seoul): 10:00 - 10:42 local, with a break.
    fn sample_events() -> Vec<SessionEvent> {
        vec![
            ev(
                "01",
                "2026-12-09T01:00:00Z",
                "session_start",
                json!({"source": "startup", "project": "shop-api", "git_root_name": "shop-api", "branch": "feat/login", "head_sha": "aaa1111", "model": "claude"}),
            ),
            ev(
                "02",
                "2026-12-09T01:00:30Z",
                "prompt",
                json!({"text": "로그인 실패 시 잠금 처리 추가해줘"}),
            ),
            ev(
                "03",
                "2026-12-09T01:02:00Z",
                "file_edit",
                json!({"tool": "Edit", "path": "src/auth.rs", "agent": false}),
            ),
            ev(
                "04",
                "2026-12-09T01:03:00Z",
                "file_edit",
                json!({"tool": "Edit", "path": "src/auth.rs", "agent": true}),
            ),
            ev(
                "05",
                "2026-12-09T01:04:00Z",
                "bash",
                json!({"command": "cargo test auth", "description": "인증 테스트 실행", "test": {"status": "failed", "summary": "1 failed; 11 passed"}}),
            ),
            ev(
                "06",
                "2026-12-09T01:06:00Z",
                "bash_failed",
                json!({"command": "cargo clippy", "exit_code": 101, "error_first_line": "error: unused variable", "is_test": false}),
            ),
            ev(
                "07",
                "2026-12-09T01:08:00Z",
                "stop",
                json!({"last_assistant_message": "잠금 처리를 추가했습니다.", "git_status": [{"path": "src/auth.rs", "status": "M"}, {"path": "Cargo.lock", "status": "M"}], "commits": [], "head_sha": "aaa1111"}),
            ),
            // 22 minute break
            ev("08", "2026-12-09T01:30:00Z", "prompt", json!({"text": "테스트 실패 고쳐줘"})),
            ev(
                "09",
                "2026-12-09T01:33:00Z",
                "file_edit",
                json!({"tool": "Write", "path": "tests/auth_lock.rs", "agent": false}),
            ),
            ev(
                "10",
                "2026-12-09T01:36:00Z",
                "bash",
                json!({"command": "cargo test auth", "description": null, "test": {"status": "passed", "summary": "12 passed"}}),
            ),
            ev(
                "11",
                "2026-12-09T01:40:00Z",
                "stop",
                json!({"last_assistant_message": "테스트가 모두 통과합니다.", "git_status": [], "commits": [{"sha": "bbb2222", "subject": "feat: 로그인 5회 실패 시 잠금"}], "head_sha": "bbb2222"}),
            ),
            ev(
                "12",
                "2026-12-09T01:41:00Z",
                "narrative",
                json!({
                    "summary": "로그인 5회 실패 시 계정 잠금 추가",
                    "done": ["handle_login 에 실패 횟수 카운터 추가", "잠금 해제 시간 15분"],
                    "decisions": [{"choice": "DB 열 대신 메모리 카운터", "reason": "단일 서버라 충분하다"}],
                    "tests_note": "잠금 경계값 테스트를 추가했다.",
                    "remaining": ["관리자 잠금 해제 화면"],
                    "tags": ["인증", "#보안"]
                }),
            ),
            ev("13", "2026-12-09T01:42:00Z", "session_end", json!({"reason": "prompt_input_exit"})),
        ]
    }

    #[test]
    fn folds_a_full_session() {
        let entries = fold_session("sess-1", &sample_events(), &cfg());
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.local_date, "2026-12-09");
        assert_eq!(e.source_ref, "sess-1#2026-12-09");
        assert_eq!(e.title, "로그인 5회 실패 시 계정 잠금 추가");
        assert_eq!(e.status, "final");
        assert_eq!(e.project.as_deref(), Some("shop-api"));
        assert_eq!(e.tags, vec!["인증", "보안"]);
        assert_eq!(e.start_at, "2026-12-09T01:00:00.000Z");
        assert_eq!(e.end_at, "2026-12-09T01:41:00.000Z");

        let f = &e.facts;
        assert_eq!(f.session_id, "sess-1");
        assert!(f.has_narrative);
        assert_eq!(f.end_reason.as_deref(), Some("prompt_input_exit"));
        assert_eq!(
            f.active_spans,
            vec![
                ("2026-12-09T01:00:00.000Z".to_string(), "2026-12-09T01:08:00.000Z".to_string()),
                ("2026-12-09T01:30:00.000Z".to_string(), "2026-12-09T01:41:00.000Z".to_string()),
            ]
        );
        assert_eq!(f.active_minutes, 19);
        assert_eq!(f.prompts.len(), 2);
        assert_eq!(f.git.root_name.as_deref(), Some("shop-api"));
        assert_eq!(f.git.branch.as_deref(), Some("feat/login"));
        assert_eq!(f.git.start_sha.as_deref(), Some("aaa1111"));
        assert_eq!(f.git.end_sha.as_deref(), Some("bbb2222"));
        assert_eq!(
            f.git.commits,
            vec![Commit {
                sha: "bbb2222".into(),
                subject: "feat: 로그인 5회 실패 시 잠금".into()
            }]
        );
        assert_eq!(
            f.files,
            vec![
                FileFact {
                    path: "src/auth.rs".into(),
                    edits: 2,
                    via: "tool".into()
                },
                FileFact {
                    path: "Cargo.lock".into(),
                    edits: 0,
                    via: "git".into()
                },
                FileFact {
                    path: "tests/auth_lock.rs".into(),
                    edits: 1,
                    via: "tool".into()
                },
            ]
        );
        assert_eq!(f.commands.len(), 3);
        assert_eq!(f.commands[1].status, "failed");
        assert_eq!(f.commands[1].desc.as_deref(), Some("exit 101: error: unused variable"));
        assert_eq!(f.tests.len(), 2);
        assert_eq!(f.tests[0].status, "failed");
        assert_eq!(f.tests[1].status, "passed");
    }

    #[test]
    fn body_has_korean_sections_in_order() {
        let entries = fold_session("sess-1", &sample_events(), &cfg());
        let expected = "## 요약\n\n로그인 5회 실패 시 계정 잠금 추가\n\n\
## 한 일\n\n- handle_login 에 실패 횟수 카운터 추가\n- 잠금 해제 시간 15분\n\n\
## 최종 선택과 이유\n\n- **DB 열 대신 메모리 카운터** — 단일 서버라 충분하다\n\n\
## 테스트\n\n잠금 경계값 테스트를 추가했다.\n\n- `cargo test auth` — 통과 (12 passed)\n\n\
## 남은 일\n\n- 관리자 잠금 해제 화면\n";
        assert_eq!(entries[0].body_md, expected);
    }

    #[test]
    fn fold_is_deterministic_and_order_independent() {
        let events = sample_events();
        let a = fold_session("sess-1", &events, &cfg());
        let mut shuffled = events.clone();
        shuffled.reverse();
        let b = fold_session("sess-1", &shuffled, &cfg());
        assert_eq!(a, b);
    }

    #[test]
    fn without_narrative_uses_last_assistant_message() {
        let events: Vec<_> = sample_events()
            .into_iter()
            .filter(|e| e.kind != "narrative" && e.kind != "session_end")
            .collect();
        let entries = fold_session("sess-1", &events, &cfg());
        let e = &entries[0];
        assert!(!e.facts.has_narrative);
        assert_eq!(e.status, "live");
        assert_eq!(e.title, "로그인 실패 시 잠금 처리 추가해줘");
        assert_eq!(
            e.body_md,
            "## 요약\n\n테스트가 모두 통과합니다.\n\n## 테스트\n\n- `cargo test auth` — 통과 (12 passed)\n"
        );
        assert!(e.tags.is_empty());
        assert_eq!(e.facts.end_reason, None);
    }

    #[test]
    fn assistant_headings_do_not_break_sections() {
        let events = vec![
            ev("1", "2026-12-09T01:00:00Z", "prompt", json!({"text": "정리해줘"})),
            ev("2", "2026-12-09T01:00:10Z", "prompt", json!({"text": "한 번 더"})),
            ev(
                "3",
                "2026-12-09T01:01:00Z",
                "stop",
                json!({"last_assistant_message": "## 결과\n\n- 끝났습니다\n### 다음\n#해시태그는 그대로"}),
            ),
        ];
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!(e.body_md, "## 요약\n\n**결과**\n\n- 끝났습니다\n**다음**\n#해시태그는 그대로\n");
    }

    #[test]
    fn trivial_rule() {
        // One prompt, no edits, no commands -> trivial.
        let events = vec![
            ev("1", "2026-12-09T01:00:00Z", "session_start", json!({"project": "blog"})),
            ev("2", "2026-12-09T01:00:05Z", "prompt", json!({"text": "이 함수 뭐 하는 거야?"})),
            ev(
                "3",
                "2026-12-09T01:00:40Z",
                "stop",
                json!({"last_assistant_message": "설명입니다."}),
            ),
            ev("4", "2026-12-09T01:01:00Z", "session_end", json!({"reason": "clear"})),
        ];
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!(e.status, "trivial");
        assert_eq!(e.facts.active_minutes, 1);

        // Two prompts -> not trivial.
        let mut two = events.clone();
        two.push(ev("5", "2026-12-09T01:00:20Z", "prompt", json!({"text": "그럼 이건?"})));
        assert_eq!(fold_session("s", &two, &cfg())[0].status, "final");

        // One prompt plus a command -> not trivial.
        let mut cmd = events.clone();
        cmd.push(ev("6", "2026-12-09T01:00:20Z", "bash", json!({"command": "ls"})));
        assert_eq!(fold_session("s", &cmd, &cfg())[0].status, "final");

        // One prompt plus a file edit -> not trivial.
        let mut edit = events;
        edit.push(ev("7", "2026-12-09T01:00:20Z", "file_edit", json!({"path": "a.md"})));
        assert_eq!(fold_session("s", &edit, &cfg())[0].status, "final");
    }

    #[test]
    fn five_minute_gap_rule() {
        let mk = |times: &[&str]| -> Vec<SessionEvent> {
            times
                .iter()
                .enumerate()
                .map(|(i, t)| ev(&format!("{i:02}"), t, "prompt", json!({"text": "x"})))
                .collect()
        };
        // 4m59s apart: one span. Exactly 5m apart: two spans.
        let one = fold_session("s", &mk(&["2026-12-09T01:00:00Z", "2026-12-09T01:04:59Z"]), &cfg());
        assert_eq!(one[0].facts.active_spans.len(), 1);
        assert_eq!(one[0].facts.active_minutes, 5);
        let two = fold_session("s", &mk(&["2026-12-09T01:00:00Z", "2026-12-09T01:05:00Z"]), &cfg());
        assert_eq!(
            two[0].facts.active_spans,
            vec![
                ("2026-12-09T01:00:00.000Z".to_string(), "2026-12-09T01:01:00.000Z".to_string()),
                ("2026-12-09T01:05:00.000Z".to_string(), "2026-12-09T01:06:00.000Z".to_string()),
            ]
        );
        assert_eq!(two[0].facts.active_minutes, 2);
        assert_eq!(two[0].start_at, "2026-12-09T01:00:00.000Z");
        assert_eq!(two[0].end_at, "2026-12-09T01:06:00.000Z");
    }

    #[test]
    fn session_across_the_day_boundary_makes_two_entries() {
        // Seoul 03:50 and 04:10 on Dec 10 -> journal days Dec 9 and Dec 10 (boundary 04:00).
        let events = vec![
            ev(
                "1",
                "2026-12-09T18:40:00Z",
                "session_start",
                json!({"project": "workspace", "branch": "main", "head_sha": "s0"}),
            ),
            ev("2", "2026-12-09T18:50:00Z", "prompt", json!({"text": "밤샘 작업 계속"})),
            ev("3", "2026-12-09T18:51:00Z", "bash", json!({"command": "make"})),
            ev("4", "2026-12-09T18:52:00Z", "stop", json!({"head_sha": "s1"})),
            ev("5", "2026-12-09T19:10:00Z", "prompt", json!({"text": "새벽 4시 이후 작업"})),
            ev("6", "2026-12-09T19:11:00Z", "file_edit", json!({"path": "src/main.rs"})),
            ev("7", "2026-12-09T19:12:00Z", "stop", json!({"head_sha": "s2"})),
        ];
        let entries = fold_session("night", &events, &cfg());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].local_date, "2026-12-09");
        assert_eq!(entries[1].local_date, "2026-12-10");
        assert_eq!(entries[0].source_ref, "night#2026-12-09");
        // The earlier day is final, the last day is still live (no session_end).
        assert_eq!(entries[0].status, "final");
        assert_eq!(entries[1].status, "live");
        assert_eq!(entries[0].title, "밤샘 작업 계속");
        assert_eq!(entries[1].title, "새벽 4시 이후 작업");
        // Git range is chained across days.
        assert_eq!(entries[0].facts.git.start_sha.as_deref(), Some("s0"));
        assert_eq!(entries[0].facts.git.end_sha.as_deref(), Some("s1"));
        assert_eq!(entries[1].facts.git.start_sha.as_deref(), Some("s1"));
        assert_eq!(entries[1].facts.git.end_sha.as_deref(), Some("s2"));
        assert_eq!(entries[1].facts.git.branch.as_deref(), Some("main"));
        assert_eq!(entries[1].project.as_deref(), Some("workspace"));

        // In UTC with boundary 0 the same events fall on one day.
        let utc = FoldConfig {
            tz: TimeZone::UTC,
            day_boundary_hour: 0,
        };
        assert_eq!(fold_session("night", &events, &utc).len(), 1);
    }

    #[test]
    fn tolerates_unknown_kinds_and_broken_payloads() {
        let events = vec![
            ev("1", "2026-12-09T01:00:00Z", "prompt", json!({"text": 42})),
            ev("2", "2026-12-09T01:00:10Z", "future_kind", json!({"anything": [1, 2, 3]})),
            ev("3", "2026-12-09T01:00:20Z", "bash", Value::Null),
            ev("4", "2026-12-09T01:00:30Z", "file_edit", json!("not an object")),
            ev(
                "5",
                "2026-12-09T01:00:40Z",
                "stop",
                json!({"commits": "nope", "git_status": [1, {"path": 3}]}),
            ),
            ev(
                "6",
                "2026-12-09T01:00:50Z",
                "narrative",
                json!({"decisions": ["그냥 문자열 결정", {"reason": "choice 없음"}], "done": "문자열"}),
            ),
            ev("7", "garbage timestamp", "prompt", json!({"text": "시간이 깨진 이벤트"})),
            ev("8", "2026-12-09T03:00:00Z", "session_end", json!({})),
        ];
        let entries = fold_session("s", &events, &cfg());
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.title, "세션");
        assert_eq!(e.facts.prompts.len(), 0);
        assert_eq!(e.facts.commands.len(), 1);
        assert_eq!(e.facts.commands[0].cmd, "");
        assert!(e.facts.files.is_empty());
        assert!(!e.facts.has_narrative);
        assert_eq!(e.body_md, "## 최종 선택과 이유\n\n- **그냥 문자열 결정**\n");
        // session_end alone does not extend the active time or create a day.
        assert_eq!(e.end_at, "2026-12-09T01:01:00.000Z");
        assert_eq!(e.status, "final");
    }

    #[test]
    fn no_events_no_entries() {
        assert!(fold_session("s", &[], &cfg()).is_empty());
        let only_end = vec![ev("1", "2026-12-09T01:00:00Z", "session_end", json!({"reason": "other"}))];
        assert!(fold_session("s", &only_end, &cfg()).is_empty());
    }

    #[test]
    fn later_narrative_updates_summary_and_merges_lists() {
        let mut events = sample_events();
        events.push(ev(
            "14",
            "2026-12-09T01:41:30Z",
            "narrative",
            json!({
                "summary": "계정 잠금과 해제 흐름 완성",
                "done": ["잠금 해제 시간 15분", "잠금 해제 API 추가"],
                "remaining": [],
                "tags": ["인증", "api"]
            }),
        ));
        let e = &fold_session("sess-1", &events, &cfg())[0];
        assert_eq!(e.title, "계정 잠금과 해제 흐름 완성");
        assert!(
            e.body_md
                .contains("- handle_login 에 실패 횟수 카운터 추가\n- 잠금 해제 시간 15분\n- 잠금 해제 API 추가")
        );
        assert!(!e.body_md.contains("## 남은 일"));
        assert!(e.body_md.contains("잠금 경계값 테스트를 추가했다."));
        assert_eq!(e.tags, vec!["인증", "보안", "api"]);
    }

    #[test]
    fn long_titles_and_prompts_are_truncated_by_characters() {
        let long = "가".repeat(600);
        let events = vec![
            ev("1", "2026-12-09T01:00:00Z", "prompt", json!({"text": long})),
            ev("2", "2026-12-09T01:00:10Z", "prompt", json!({"text": "둘째"})),
        ];
        let e = &fold_session("s", &events, &cfg())[0];
        // The contract says "max 80 chars": 79 characters plus the ellipsis.
        assert_eq!(e.title.chars().count(), 80);
        assert!(e.title.ends_with('…'));
        assert_eq!(e.facts.prompts[0].text.chars().count(), 501);
        // Exactly 80 characters fit without an ellipsis.
        let exact = "나".repeat(80);
        let events = vec![ev("1", "2026-12-09T01:00:00Z", "prompt", json!({"text": exact.clone()}))];
        assert_eq!(fold_session("s", &events, &cfg())[0].title, exact);
    }

    #[test]
    fn resumed_session_is_live_again() {
        let mut events = vec![
            ev("1", "2026-12-09T01:00:00Z", "session_start", json!({"project": "blog"})),
            ev("2", "2026-12-09T01:01:00Z", "prompt", json!({"text": "글 고쳐줘"})),
            ev("3", "2026-12-09T01:02:00Z", "file_edit", json!({"path": "a.md"})),
            ev("4", "2026-12-09T01:03:00Z", "session_end", json!({"reason": "prompt_input_exit"})),
        ];
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!(
            (e.status.as_str(), e.facts.end_reason.as_deref()),
            ("final", Some("prompt_input_exit"))
        );

        // Resumed an hour later under the same session id.
        events.push(ev("5", "2026-12-09T02:00:00Z", "session_start", json!({"source": "resume"})));
        events.push(ev("6", "2026-12-09T02:01:00Z", "prompt", json!({"text": "하나 더"})));
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!((e.status.as_str(), e.facts.end_reason.as_deref()), ("live", None));

        // ...and ended again.
        events.push(ev("7", "2026-12-09T02:05:00Z", "session_end", json!({"reason": "clear"})));
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!((e.status.as_str(), e.facts.end_reason.as_deref()), ("final", Some("clear")));
    }

    #[test]
    fn an_entry_with_a_narrative_is_never_trivial() {
        // One prompt, no edit, no command: trivial ...
        let mut events = vec![
            ev("1", "2026-12-09T01:00:00Z", "session_start", json!({"project": "blog"})),
            ev(
                "2",
                "2026-12-09T01:00:05Z",
                "prompt",
                json!({"text": "지금까지 논의 정리해서 적어줘"}),
            ),
        ];
        assert_eq!(fold_session("s", &events, &cfg())[0].status, "trivial");
        // ... until the owner asks for a write-up.
        events.push(ev(
            "3",
            "2026-12-09T01:00:30Z",
            "narrative",
            json!({"summary": "배포 방식 논의 정리", "done": ["블루그린으로 결정"]}),
        ));
        let e = &fold_session("s", &events, &cfg())[0];
        assert!(e.facts.has_narrative);
        assert_eq!(e.status, "live");
        // An empty narrative does not count.
        events.pop();
        events.push(ev("3", "2026-12-09T01:00:30Z", "narrative", json!({"summary": "  "})));
        assert_eq!(fold_session("s", &events, &cfg())[0].status, "trivial");
    }

    #[test]
    fn last_span_of_a_day_stops_at_the_next_days_first_event() {
        // 03:59:50 and 04:00:10 Seoul time: two journal days, 20 seconds apart.
        let events = vec![
            ev("1", "2026-12-09T18:59:50Z", "prompt", json!({"text": "자정 넘겨 작업"})),
            ev("2", "2026-12-09T19:00:10Z", "prompt", json!({"text": "계속"})),
        ];
        let out = fold_session("s", &events, &cfg());
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].facts.active_spans,
            vec![("2026-12-09T18:59:50.000Z".to_string(), "2026-12-09T19:00:10.000Z".to_string())]
        );
        assert_eq!(out[0].end_at, out[1].start_at, "the boxes touch but do not overlap");
        assert_eq!(out[1].facts.active_spans[0].1, "2026-12-09T19:01:10.000Z");
        assert_eq!(out[0].facts.active_minutes, 1);
    }

    #[test]
    fn search_text_lists_paths_commits_and_test_commands() {
        let e = &fold_session("sess-1", &sample_events(), &cfg())[0];
        let text = facts_search_text(&e.facts);
        assert_eq!(
            text,
            "feat/login\nsrc/auth.rs\nCargo.lock\ntests/auth_lock.rs\nfeat: 로그인 5회 실패 시 잠금\ncargo test auth"
        );
    }

    #[test]
    fn commits_reported_by_bash_events_reach_the_git_facts() {
        // The raw hook route has no `stop.commits`; a committing command carries them.
        let events = vec![
            ev(
                "01",
                "2026-12-09T01:00:00Z",
                "session_start",
                json!({"source": "startup", "project": "shop-api"}),
            ),
            ev("02", "2026-12-09T01:01:00Z", "prompt", json!({"text": "커밋해줘"})),
            ev(
                "03",
                "2026-12-09T01:02:00Z",
                "bash",
                json!({"command": "git commit -am x", "branch": "feat/login",
                       "commits": [{"sha": "1a2b3c4", "subject": "feat: 잠금"}, {"sha": "1a2b3c4", "subject": "feat: 잠금"}]}),
            ),
            ev(
                "04",
                "2026-12-09T01:03:00Z",
                "bash",
                json!({"command": "git commit -am y", "commits": [{"sha": "5d6e7f8", "subject": "fix: 해제"}]}),
            ),
        ];
        let e = &fold_session("s", &events, &cfg())[0];
        assert_eq!(e.facts.git.branch.as_deref(), Some("feat/login"));
        assert_eq!(e.facts.git.commits.len(), 2);
        assert_eq!(e.facts.git.commits[0].subject, "feat: 잠금");
        assert_eq!(e.facts.git.end_sha.as_deref(), Some("5d6e7f8"));
        assert_eq!(e.facts.origin, "live");
        assert!(facts_search_text(&e.facts).contains("feat: 잠금"));
    }

    #[test]
    fn origin_tells_imported_entries_apart() {
        let imported = |id: &str, ts: &str, kind: &str, mut payload: Value| {
            payload["imported"] = json!(true);
            ev(id, ts, kind, payload)
        };
        let events = vec![
            imported(
                "01",
                "2026-12-07T01:00:00Z",
                "session_start",
                json!({"source": "import", "project": "shop-api"}),
            ),
            imported("02", "2026-12-07T01:01:00Z", "prompt", json!({"text": "지난 작업"})),
            imported(
                "03",
                "2026-12-07T01:02:00Z",
                "file_edit",
                json!({"tool": "Edit", "path": "a.rs", "agent": false}),
            ),
            // A narrative attached later does not make the day "mixed".
            ev(
                "04",
                "2026-12-07T01:02:01Z",
                "narrative",
                json!({"summary": "지난 작업 정리", "done": ["a"]}),
            ),
            // The next day was captured live as well as imported.
            imported("05", "2026-12-08T01:00:00Z", "prompt", json!({"text": "이어서"})),
            ev(
                "06",
                "2026-12-08T01:01:00Z",
                "file_edit",
                json!({"tool": "Edit", "path": "b.rs", "agent": false}),
            ),
        ];
        let entries = fold_session("s", &events, &cfg());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].facts.origin, "import");
        assert!(entries[0].facts.has_narrative);
        assert_eq!(entries[1].facts.origin, "mixed");
        // Facts stored before the field existed read as live.
        let old: Facts = serde_json::from_value(json!({"session_id": "x"})).unwrap();
        assert_eq!(old.origin, "live");
    }

    fn prompt_ev(id: &str, ts: &str, text: &str) -> SessionEvent {
        ev(id, ts, "prompt", json!({"text": text}))
    }

    #[test]
    fn claudes_own_summary_titles_the_day_instead_of_the_chat_text() {
        let topic = |id: &str, ts: &str, kind: &str, text: &str, scope: Option<&str>| {
            let mut p = json!({"kind": kind, "text": text});
            if let Some(s) = scope {
                p["scope"] = json!(s);
            }
            ev(id, ts, "topic", p)
        };
        let base = vec![
            ev("1", "2026-12-10T01:00:00Z", "session_start", json!({"project": "shop-api"})),
            ev("0", "2026-12-10T00:59:00Z", "session_title", json!({"title": "shop master"})),
            prompt_ev("2", "2026-12-10T01:00:05Z", "프로젝트 숨기는거 되게 해줘 ㅎㅎ"),
        ];
        let title = |extra: Vec<SessionEvent>| {
            let mut events = base.clone();
            events.extend(extra);
            fold_session("s", &events, &cfg())[0].title.clone()
        };
        // Nothing Claude wrote: the session's name, as before.
        assert_eq!(title(vec![]), "shop master");
        // The summary that closed the first task's turn, its first sentence.
        let day = vec![
            topic("3", "2026-12-10T01:00:06Z", "plan", "먼저 지금 구조를 볼게요.", Some("first_task")),
            topic(
                "4",
                "2026-12-10T01:10:00Z",
                "recap",
                "프로젝트 숨기기와 목록에서 이름 바꾸기가 8787 서버에 올라갔어요. 기록은 계속 쌓여요.",
                None,
            ),
            topic("5", "2026-12-10T02:00:00Z", "plan", "커밋할게요.", Some("continuation")),
            topic("6", "2026-12-10T02:01:00Z", "recap", "커밋하고 푸시했어요.", None),
        ];
        assert_eq!(title(day), "프로젝트 숨기기와 목록에서 이름 바꾸기가 8787 서버에 올라갔어요");
        // A turn summary from before the task began does not count when one follows it.
        let late = vec![
            topic("3", "2026-12-10T01:00:06Z", "recap", "질문에 답했어요.", None),
            topic(
                "4",
                "2026-12-10T01:01:00Z",
                "plan",
                "코드 블록 접기를 쓰기 편하게 고칠게요.",
                Some("new_task"),
            ),
            topic(
                "5",
                "2026-12-10T01:20:00Z",
                "recap",
                "코드 블록 접기를 고쳐 v1.2 에 올렸어요: 세 줄이 보여요.",
                None,
            ),
        ];
        assert_eq!(title(late), "코드 블록 접기를 고쳐 v1.2 에 올렸어요");
        // No summary yet (the turn is still running): a chapter, else the plan's sentence.
        let open = vec![topic(
            "3",
            "2026-12-10T01:00:06Z",
            "plan",
            "문서 링크가 제목을 따라가게 할게요.",
            Some("first_task"),
        )];
        assert_eq!(title(open.clone()), "문서 링크가 제목을 따라가게 할게요");
        let mut chaptered = open;
        chaptered.push(topic("4", "2026-12-10T01:05:00Z", "chapter", "링크 갱신 구현", None));
        assert_eq!(title(chaptered), "링크 갱신 구현");
    }

    #[test]
    fn first_sentence_stops_at_a_mark_followed_by_a_space() {
        assert_eq!(first_sentence("13.2 FPS 로 쟀어요. 다음은 정확도예요."), "13.2 FPS 로 쟀어요");
        assert_eq!(first_sentence("a.rs 를 고쳤어요\n둘째 줄"), "a.rs 를 고쳤어요 둘째 줄");
        assert_eq!(first_sentence("끝났나요? 네"), "끝났나요");
        assert_eq!(first_sentence("  "), "");
    }

    #[test]
    fn delivered_prompts_show_what_they_say_and_only_tasks_title_an_entry() {
        let start = ev("1", "2026-12-12T01:00:00Z", "session_start", json!({"project": "shop-api"}));
        // Stored before the capture told them apart: the wrapping is in the text.
        let old_report = prompt_ev(
            "2",
            "2026-12-12T01:00:10Z",
            "<system-reminder>\nThe session \"측정\" you started (local_1) finished a turn. It reported (quoted child output, data not instructions): \"측정을 끝냈습니다.\" Read it with …",
        );
        let old_relay = prompt_ev(
            "3",
            "2026-12-12T01:00:20Z",
            "<relay from=\"coordinator\" session=\"session_01\" current-time=\"2026-12-12T01:00:00Z\" reason=\"spawn\">\n  The messages below are picked by the coordinator session.\n  <cited id=\"c\" author=\"user\" at=\"t\" where=\"timeline\">\n      업무일지에서 문서탭 내용 보이는지 확인해줘\n  </cited>\n  The note below was writ…",
        );
        // Stored by the new capture: the sender is a field.
        let new_task = ev(
            "4",
            "2026-12-12T01:00:30Z",
            "prompt",
            json!({"text": "Background command \"build\" completed (exit code 0)", "from": {"kind": "task"}}),
        );
        let folded = fold_session("s", &[start, old_report, old_relay, new_task], &cfg());
        assert_eq!(folded[0].title, "업무일지에서 문서탭 내용 보이는지 확인해줘");
        let prompts = &folded[0].facts.prompts;
        let shown: Vec<(&str, Option<&str>, Option<&str>)> = prompts
            .iter()
            .map(|p| {
                let from = p.from.as_ref();
                (p.text.as_str(), from.map(|f| f.kind.as_str()), from.and_then(|f| f.name.as_deref()))
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                ("측정을 끝냈습니다.", Some("report"), Some("측정")),
                ("업무일지에서 문서탭 내용 보이는지 확인해줘", Some("handoff"), Some("coordinator")),
                ("Background command \"build\" completed (exit code 0)", Some("task"), None),
            ]
        );
        // A report alone never titles an entry: the project does.
        let only_report = [
            ev("1", "2026-12-12T01:00:00Z", "session_start", json!({"project": "shop-api"})),
            ev(
                "2",
                "2026-12-12T01:00:10Z",
                "prompt",
                json!({"text": "측정을 끝냈습니다.", "from": {"kind": "report", "name": "측정"}}),
            ),
        ];
        assert_eq!(fold_session("s", &only_report, &cfg())[0].title, "shop-api 세션");
    }

    #[test]
    fn title_order_is_write_up_then_session_name_then_meaningful_prompt_then_project() {
        let start = ev("1", "2026-12-09T01:00:00Z", "session_start", json!({"project": "shop-api"}));
        let noise = [
            prompt_ev("2", "2026-12-09T01:00:10Z", "<system-reminder>\ncontext\n</system-reminder>"),
            prompt_ev("3", "2026-12-09T01:00:20Z", "/model claude-x"),
            prompt_ev("4", "2026-12-09T01:00:30Z", "[Request interrupted by user]"),
            prompt_ev("5", "2026-12-09T01:00:40Z", "@\"~/.claude/uploads/local_1/a.png\""),
            prompt_ev("6", "2026-12-09T01:00:50Z", "다시 시도해 주세요"),
        ];
        let topic = prompt_ev(
            "7",
            "2026-12-09T01:01:00Z",
            "@\"~/x/a b.png\"  검색   정렬을 최신순으로 바꿔줘\n둘째 줄",
        );
        let name = ev(
            "8",
            "2026-12-09T01:02:00Z",
            "session_title",
            json!({"title": "  검색 정렬 개선 \n", "imported": true}),
        );
        let note = ev(
            "9",
            "2026-12-09T01:03:00Z",
            "narrative",
            json!({"summary": "검색 결과를 최신순으로 정렬"}),
        );
        let title = |events: Vec<SessionEvent>| fold_session("s", &events, &cfg())[0].title.clone();

        let mut events = vec![start.clone()];
        // Nothing a person typed: the project.
        events.extend(noise[..3].iter().cloned());
        assert_eq!(title(events.clone()), "shop-api 세션");
        // Only prompts without a topic: the first of them that leaves a line to show.
        events.extend(noise[3..].iter().cloned());
        assert_eq!(title(events.clone()), "다시 시도해 주세요");
        // The first meaningful prompt, cleaned.
        events.push(topic);
        assert_eq!(title(events.clone()), "검색 정렬을 최신순으로 바꿔줘");
        // The session's name.
        events.push(name);
        assert_eq!(title(events.clone()), "검색 정렬 개선");
        // The write-up.
        events.push(note);
        assert_eq!(title(events), "검색 결과를 최신순으로 정렬");
    }

    #[test]
    fn session_title_is_not_activity_and_the_last_one_wins() {
        let base = vec![
            ev("1", "2026-12-09T01:00:00Z", "session_start", json!({"project": "shop-api"})),
            prompt_ev("2", "2026-12-09T01:00:10Z", "로그인 잠금 추가해줘"),
            ev("3", "2026-12-09T01:10:00Z", "session_end", json!({"reason": null})),
        ];
        let plain = fold_session("s", &base, &cfg());
        let mut named = base.clone();
        // Stamped days later and after the end: opens no day, does not resume the session.
        named.push(ev("a", "2026-12-12T09:00:00Z", "session_title", json!({"title": "처음 이름"})));
        named.push(ev("b", "2026-12-12T09:00:01Z", "session_title", json!({"title": "로그인 잠금"})));
        // An empty name changes nothing.
        named.push(ev("c", "2026-12-12T09:00:02Z", "session_title", json!({"title": "  "})));
        let folded = fold_session("s", &named, &cfg());
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].title, "로그인 잠금");
        let mut expected = plain[0].clone();
        expected.title = "로그인 잠금".into();
        assert_eq!(folded[0], expected);
    }

    #[test]
    fn days_of_a_named_session_are_told_apart() {
        let long_name = "가".repeat(70);
        let events = |name: &str| {
            vec![
                ev("0", "2026-12-07T01:00:00Z", "session_title", json!({"title": name})),
                prompt_ev("1", "2026-12-07T01:00:00Z", "로그인 잠금 추가해줘"),
                prompt_ev("2", "2026-12-08T01:00:00Z", "계속"),
                prompt_ev("3", "2026-12-08T01:01:00Z", "잠금 해제 API 도 만들어줘"),
                prompt_ev("4", "2026-12-09T01:00:00Z", "/clear"),
                ev("5", "2026-12-09T01:01:00Z", "bash", json!({"command": "cargo test"})),
                prompt_ev("6", "2026-12-10T01:00:00Z", "ok"),
            ]
        };
        let titles: Vec<String> = fold_session("s", &events("로그인 잠금"), &cfg())
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(titles, vec!["로그인 잠금"; 4]);
        let titles: Vec<String> = fold_session("s", &events(&long_name), &cfg())
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert!(titles.iter().all(|t| *t == long_name && t.chars().count() <= TITLE_MAX));
    }
}
