//! Which prompts say what a session was about.
//!
//! A journal entry without a write-up is titled after a prompt. Many stored prompts are not
//! a topic at all: text Claude Code put into the conversation itself, a slash command, an
//! attachment on its own, "continue". The functions here are pure and work on the text as
//! it is stored (redacted, possibly cut at the storage limit).

use std::borrow::Cow;

/// What a prompt is worth as the title of a journal entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptClass {
    /// Names something to work on.
    Topic,
    /// Typed by a person but carries no topic: a short continuation ("계속", "ok"), only a
    /// link, only an attachment, a pasted log line. Used when a day has nothing better.
    Weak,
    /// Not a title under any circumstances: text of the harness (`<system-reminder>` and
    /// other tag blocks, `[Request interrupted by user]`) and slash commands (`/model x`).
    Harness,
}

/// Prompts that only tell Claude to go on, compared without whitespace, case and trailing
/// punctuation.
const CONTINUATIONS: &[&str] = &[
    "다시시도해주세요",
    "다시시도해줘",
    "다시시도",
    "다시해주세요",
    "다시해줘",
    "다시해봐",
    "재시도해줘",
    "이어서진행해줘",
    "이어서진행해주세요",
    "이어서진행",
    "이어서해줘",
    "이어서해주세요",
    "이어서계속해줘",
    "계속",
    "계속해",
    "계속해줘",
    "계속해주세요",
    "계속진행",
    "계속진행해",
    "계속진행해줘",
    "계속진행해주세요",
    "진행해",
    "진행해줘",
    "진행해주세요",
    "진행상황알려줘",
    "진행상황알려주세요",
    "진행상황",
    "어디까지했어",
    "어디까지됐어",
    "그렇게해줘",
    "그렇게해주세요",
    "그대로진행해줘",
    "그대로진행해주세요",
    "네진행해줘",
    "네진행해주세요",
    "응진행해줘",
    "좋아진행해줘",
    "좋아요진행해주세요",
    "확인했어",
    "확인했습니다",
    "감사합니다",
    "고마워",
    "continue",
    "pleasecontinue",
    "continueplease",
    "keepgoing",
    "goahead",
    "goon",
    "proceed",
    "pleaseproceed",
    "resume",
    "retry",
    "tryagain",
    "pleasetryagain",
    "ok",
    "okay",
    "yes",
    "yesplease",
    "thanks",
    "thankyou",
    "lgtm",
];

/// A prompt shorter than this (in characters, after cleaning) is a continuation.
const MIN_TOPIC_CHARS: usize = 6;

/// The name of a harness block opening `<name>` at the start of `text`. Claude Code names
/// its blocks in lower case with a `-` or `_` (`system-reminder`, `local-command-stdout`,
/// `task-notification`, `ide_opened_file`); anything else (`<T>`, `<div>`) is text a person
/// wrote.
fn leading_block(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('<')?;
    let name = &rest[..rest.find('>')?];
    let shaped = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
        && name.contains(['-', '_']);
    shaped.then_some(name)
}

/// The text after the harness blocks at its start (`<system-reminder>…</system-reminder>`
/// and the like): what a person typed below text the harness put above it. `None` when the
/// text starts with a block that is not closed (the stored text was cut inside it), or is
/// a slash command record (`<command-name>`); empty when nothing follows the blocks.
pub fn strip_leading_blocks(text: &str) -> Option<&str> {
    let mut rest = text.trim_start();
    while let Some(name) = leading_block(rest) {
        if name.starts_with("command-") {
            return None;
        }
        let close = format!("</{name}>");
        let at = rest.find(&close)?;
        rest = rest[at + close.len()..].trim_start();
    }
    Some(rest)
}

fn is_interruption(text: &str) -> bool {
    text.starts_with("[Request interrupted")
}

/// `/model x`, `/clear`, `/plugin:skill args`: a slash, a letter, and no further slash in
/// the first word (so `/home/u/file.rs 봐줘` is not one).
fn is_slash_command(text: &str) -> bool {
    let Some(word) = text.split_whitespace().next() else {
        return false;
    };
    let Some(name) = word.strip_prefix('/') else {
        return false;
    };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

/// The text after attachment mentions at its start: `@"path with spaces"` or `@path`.
fn strip_leading_mentions(text: &str) -> &str {
    let mut rest = text.trim_start();
    loop {
        let Some(after) = rest.strip_prefix('@') else {
            return rest;
        };
        let next = if let Some(quoted) = after.strip_prefix('"') {
            match quoted.find('"') {
                Some(end) => &quoted[end + 1..],
                // An unclosed quote: the stored text was cut inside the path.
                None => "",
            }
        } else {
            // A lone "@" or "@ " is not a mention.
            match after.chars().next() {
                Some(c) if !c.is_whitespace() => after.find(char::is_whitespace).map(|i| &after[i..]).unwrap_or(""),
                _ => return rest,
            }
        };
        rest = next.trim_start();
    }
}

fn digits(s: &str, n: usize) -> bool {
    s.len() >= n && s.as_bytes()[..n].iter().all(u8::is_ascii_digit)
}

/// `HH:MM` at the start of `s`.
fn starts_with_clock(s: &str) -> bool {
    digits(s, 2) && s.as_bytes().get(2) == Some(&b':') && digits(&s[3..], 2)
}

/// `YYYY-MM-DD` or `YYYY/MM/DD` at the start of `s`.
fn starts_with_date(s: &str) -> bool {
    let b = s.as_bytes();
    digits(s, 4)
        && matches!(b.get(4), Some(b'-' | b'/'))
        && digits(&s[5..], 2)
        && matches!(b.get(7), Some(b'-' | b'/'))
        && digits(&s[8..], 2)
}

/// A line pasted from a log: it starts with a time stamp (`2026-12-07 10:15:02 …`,
/// `2026-12-07T01:15:02Z …`, `10:15:02 …`), or with a bracketed date, time or level
/// (`[2026-…`, `[10:15:02]`, `[ERROR]`). A date alone ("2026-12-07 회의 정리") is not a log line.
fn is_log_line(line: &str) -> bool {
    if starts_with_date(line) {
        let after = &line[10..];
        return after.strip_prefix(['T', ' ', '_']).is_some_and(starts_with_clock);
    }
    if starts_with_clock(line) && line.as_bytes().get(5) == Some(&b':') {
        return true;
    }
    if let Some(inner) = line.strip_prefix('[') {
        if starts_with_date(inner) || starts_with_clock(inner) || digits(inner, 4) {
            return true;
        }
        let level = inner.split(']').next().unwrap_or("").trim();
        return matches!(
            level.to_ascii_uppercase().as_str(),
            "ERROR" | "WARN" | "WARNING" | "INFO" | "DEBUG" | "TRACE" | "FATAL" | "PANIC"
        );
    }
    false
}

fn is_only_url(line: &str) -> bool {
    (line.starts_with("http://") || line.starts_with("https://")) && !line.contains(char::is_whitespace)
}

fn is_continuation(line: &str) -> bool {
    if line.chars().count() < MIN_TOPIC_CHARS {
        return true;
    }
    let key: String = line
        .trim_end_matches(['.', '!', '?', '~', '。', '…', ' '])
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',')
        .flat_map(char::to_lowercase)
        .collect();
    CONTINUATIONS.contains(&key.as_str())
}

/// What a person wrote inside a wake record. A session started by a mention (from a chat
/// channel) gets its request wrapped by the harness:
/// `<wake reason="mention" …><project …><message trigger="true" …>TEXT</message></project></wake>`.
/// The text of the message that triggered it (else of the last message) is the prompt;
/// anything else is returned as it is. Empty when the record carries no message.
pub fn unwrap_wake(text: &str) -> Cow<'_, str> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with("<wake ") && !trimmed.starts_with("<wake>") {
        return Cow::Borrowed(text);
    }
    let open = trimmed
        .match_indices("<message ")
        .map(|(at, _)| at)
        .filter(|at| trimmed[*at..].split('>').next().is_some_and(|tag| tag.contains("trigger=\"true\"")))
        .last()
        .or_else(|| trimmed.rfind("<message "));
    let Some(body_at) = open.and_then(|at| trimmed[at..].find('>').map(|gt| at + gt + 1)) else {
        return Cow::Borrowed("");
    };
    let body = &trimmed[body_at..];
    // A stored text may have been cut before the closing tag.
    let body = body.find("</message>").map_or(body, |end| &body[..end]);
    Cow::Owned(
        body.trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// One line to show for a prompt: leading harness blocks and attachment mentions removed,
/// then the first non-empty line with its whitespace collapsed. Empty when nothing a
/// person wrote is left.
pub fn prompt_line(text: &str) -> Cow<'_, str> {
    let Some(rest) = strip_leading_blocks(text) else {
        return Cow::Borrowed("");
    };
    let rest = strip_leading_mentions(rest);
    let line = rest.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.split(' ').all(|w| !w.is_empty() && !w.contains(char::is_whitespace)) {
        Cow::Borrowed(line)
    } else {
        Cow::Owned(line.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

/// Classify a stored prompt.
pub fn classify_prompt(text: &str) -> PromptClass {
    let Some(rest) = strip_leading_blocks(text) else {
        return PromptClass::Harness;
    };
    if rest.is_empty() || is_interruption(rest) || is_slash_command(rest) {
        return PromptClass::Harness;
    }
    let line = prompt_line(text);
    if line.is_empty() || is_only_url(&line) || is_log_line(&line) || is_continuation(&line) {
        return PromptClass::Weak;
    }
    PromptClass::Topic
}

/// True for a prompt that names something to work on.
pub fn is_meaningful_prompt(text: &str) -> bool {
    classify_prompt(text) == PromptClass::Topic
}

fn first_line_of<'a>(prompts: impl Iterator<Item = &'a str>, class: PromptClass) -> Option<Cow<'a, str>> {
    prompts
        .filter(|p| classify_prompt(p) == class)
        .map(prompt_line)
        .find(|l| !l.is_empty())
}

/// The line of the first meaningful prompt, from a day's prompts in order.
pub fn first_meaningful_line<'a>(prompts: impl Iterator<Item = &'a str>) -> Option<Cow<'a, str>> {
    first_line_of(prompts, PromptClass::Topic)
}

/// The line to title a day with, from its prompts in order: the first meaningful prompt, or
/// else the first one a person typed that leaves a line to show. `None` when the day has
/// neither.
pub fn title_prompt<'a>(prompts: impl Iterator<Item = &'a str> + Clone) -> Option<Cow<'a, str>> {
    first_meaningful_line(prompts.clone()).or_else(|| first_line_of(prompts, PromptClass::Weak))
}

#[cfg(test)]
mod tests {
    use super::*;
    use PromptClass::*;

    #[test]
    fn a_wake_record_gives_the_message_that_triggered_it() {
        let wake = "<wake reason=\"mention\" current-time=\"2026-12-08T03:24:57Z\">\n  <project id=\"chan_1\" type=\"project\">\n    <message from=\"human\" id=\"a\">앞선 말</message>\n    <message trigger=\"true\" from=\"human\" id=\"b\" mention=\"true\">A -&gt; B 로 정리해서 git에 올려줘</message>\n  </project>\n</wake>";
        assert_eq!(unwrap_wake(wake), "A -> B 로 정리해서 git에 올려줘");
        assert_eq!(classify_prompt(&unwrap_wake(wake)), PromptClass::Topic);
        assert_eq!(unwrap_wake("<wake reason=\"x\"><message trigger=\"true\">잘린 글…"), "잘린 글…");
        assert_eq!(unwrap_wake("<wake reason=\"timer\"></wake>"), "");
        assert_eq!(unwrap_wake("그냥 질문"), "그냥 질문");
    }

    #[test]
    fn harness_text_is_never_a_topic() {
        for text in [
            "<system-reminder>\nToday's date is 2026-12-07.\n</system-reminder>",
            "<system-reminder>cut in the middle of the block…",
            "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>opus</command-args>",
            "<local-command-stdout>Set model to opus</local-command-stdout>",
            "<local-command-caveat>Caveat: the messages below…</local-command-caveat>",
            "<task-notification><task-id>7</task-id></task-notification>",
            "[Request interrupted by user]",
            "[Request interrupted by user for tool use]",
            "/model claude-opus-5-5",
            "/clear",
            "/kjko-workspace-journal:import",
            "  /compact 요약만 남겨",
        ] {
            assert_eq!(classify_prompt(text), Harness, "{text}");
            assert!(!is_meaningful_prompt(text));
        }
    }

    #[test]
    fn prompts_without_a_topic_are_weak() {
        for text in [
            "@\"~/.claude/uploads/local_1234/screenshot one.png\"",
            "@src/auth.rs",
            "@\"~/.claude/uploads/local_1\" @notes.md",
            "@\"~/.claude/uploads/cut-inside-the-pa…",
            "https://example.com/issues/42?tab=log",
            "2026-12-07 10:15:02 ERROR connection refused (os error 111)",
            "2026-12-07T01:15:02.113Z WARN retrying",
            "[2026-12-07 10:15:02] worker exited",
            "[2026/12/07] started",
            "10:15:02.113 [main] DEBUG pool - closed",
            "[ERROR] build failed",
            "다시 시도해 주세요",
            "다시 시도해 주세요.",
            "이어서 진행해줘",
            "계속",
            "계속 진행해줘!",
            "진행상황 알려줘",
            "진행 상황 알려줘?",
            "continue",
            "Continue.",
            "Please continue",
            "OK",
            "ok",
            "go ahead",
            "네",
            "ㅇㅇ",
            "abcde",
            "가나다라마",
        ] {
            assert_eq!(classify_prompt(text), Weak, "{text}");
        }
    }

    #[test]
    fn prompts_that_name_work_are_topics() {
        for text in [
            "로그인 실패 시 잠금 처리 추가해줘",
            "로그인 수정",
            "fix the flaky retry test",
            "/home/u/work/shop-api/src/auth.rs 파일에서 잠금 로직 찾아줘",
            "@src/auth.rs 여기 잠금 로직 설명해줘",
            "@\"~/.claude/uploads/local_1/shot.png\" 이 화면처럼 버튼 정렬 고쳐줘",
            "https://example.com/issues/42 이 이슈 재현해줘",
            "2026-12-07 회의 내용을 문서로 정리해줘",
            "<system-reminder>\ncontext\n</system-reminder>\n\n검색 결과 정렬을 최신순으로 바꿔줘",
            "계속 실패하는 테스트 원인 찾아줘",
            "[WIP] 브랜치 정리 방법 알려줘",
            "<T> 제네릭 경계가 왜 필요한지 설명해줘",
        ] {
            assert_eq!(classify_prompt(text), Topic, "{text}");
            assert!(is_meaningful_prompt(text));
        }
    }

    #[test]
    fn prompt_line_drops_blocks_and_mentions_and_collapses_whitespace() {
        assert_eq!(prompt_line("  로그인   고쳐줘 \n둘째 줄"), "로그인 고쳐줘");
        assert_eq!(
            prompt_line("@\"~/.claude/uploads/local_1/a b.png\"   이 화면\t고쳐줘"),
            "이 화면 고쳐줘"
        );
        assert_eq!(prompt_line("@a.rs @b.rs\n두 파일 비교해줘"), "두 파일 비교해줘");
        assert_eq!(
            prompt_line("<system-reminder>a</system-reminder>\n<ide_opened_file>b</ide_opened_file>\n정렬 바꿔줘"),
            "정렬 바꿔줘"
        );
        assert_eq!(prompt_line("<system-reminder>cut…"), "");
        assert_eq!(prompt_line("@\"only an attachment\""), "");
        assert_eq!(prompt_line("메일은 a@b.com 으로"), "메일은 a@b.com 으로");
        assert_eq!(prompt_line("@ 기호로 시작"), "@ 기호로 시작");
        assert!(matches!(prompt_line("이미 깔끔한 한 줄"), Cow::Borrowed(_)));
    }

    #[test]
    fn strip_leading_blocks_tells_typed_text_from_harness_text() {
        assert_eq!(strip_leading_blocks("그냥 글"), Some("그냥 글"));
        assert_eq!(strip_leading_blocks("<system-reminder>x</system-reminder>"), Some(""));
        assert_eq!(strip_leading_blocks("<system-reminder>x</system-reminder>\n\n질문"), Some("질문"));
        assert_eq!(strip_leading_blocks("<system-reminder>never closed"), None);
        assert_eq!(strip_leading_blocks("<command-name>/x</command-name>"), None);
        // Not a tag: stays as typed.
        assert_eq!(strip_leading_blocks("< 5 인 경우만"), Some("< 5 인 경우만"));
        assert_eq!(strip_leading_blocks("<T> 제네릭"), Some("<T> 제네릭"));
        assert_eq!(strip_leading_blocks("<div>x</div> 고쳐줘"), Some("<div>x</div> 고쳐줘"));
    }

    #[test]
    fn title_prompt_prefers_a_topic_then_anything_typed() {
        let day = [
            "<system-reminder>x</system-reminder>",
            "/model opus",
            "계속",
            "@\"~/.claude/uploads/local_1/a.png\"",
            "검색 정렬 바꿔줘",
            "테스트도 추가해줘",
        ];
        assert_eq!(title_prompt(day.iter().copied()).as_deref(), Some("검색 정렬 바꿔줘"));
        assert_eq!(first_meaningful_line(day.iter().copied()).as_deref(), Some("검색 정렬 바꿔줘"));
        let weak_only = ["[Request interrupted by user]", "@a.png", "다시 시도해 주세요", "ok"];
        assert_eq!(title_prompt(weak_only.iter().copied()).as_deref(), Some("다시 시도해 주세요"));
        assert_eq!(first_meaningful_line(weak_only.iter().copied()), None);
        let harness_only = [
            "/clear",
            "[Request interrupted by user]",
            "<local-command-stdout>ok</local-command-stdout>",
        ];
        assert_eq!(title_prompt(harness_only.iter().copied()), None);
        assert_eq!(title_prompt(std::iter::empty()), None);
    }
}
