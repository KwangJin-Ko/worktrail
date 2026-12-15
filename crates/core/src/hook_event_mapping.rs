//! Claude Code hook input (the JSON a hook receives) -> contract event payloads (design 7.2,
//! `docs/api-v1.md`).
//!
//! Two callers share this module: the native capture client (`worktrail-hook`), which
//! maps on the laptop and adds git facts it reads locally, and the server's raw hook ingest
//! (`POST /api/v1/ingest/claude-code/hook`), which receives the unmodified hook input from a
//! `curl` hook and maps it there.
//!
//! Every function here is pure: it gets the parsed input and a context, and returns a
//! payload. Nothing is assumed about the input: each field is looked up by name and used
//! only when it has the expected type, so a renamed or missing field loses that one detail
//! and nothing else. See `plugin-native/HOOK-CONTRACT.md` for what the documentation promises.
//!
//! What is never recorded: tool output, file contents, old/new strings of an edit.

use crate::model::{
    BashFailedPayload, BashPayload, Commit, FileEditPayload, GitStatusEntry, PromptFrom, PromptPayload, SessionEndPayload,
    SessionStartPayload, StopPayload, TopicPayload,
};
use crate::redact::Redactor;
use crate::test_commands;
use crate::text::truncate_chars;
use serde_json::Value;

pub const PROMPT_MAX: usize = 500;
/// The name of the session that delivered a prompt, in characters.
pub const SENDER_MAX: usize = 120;
pub const COMMAND_MAX: usize = 300;
pub const DESCRIPTION_MAX: usize = 200;
pub const LAST_MESSAGE_MAX: usize = 4000;
pub const ERROR_LINE_MAX: usize = 200;
const MAX_COMMITS_PER_COMMAND: usize = 20;

/// The hook events this client handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PostToolUse,
    PostToolUseFailure,
    PreCompact,
    Stop,
    SessionEnd,
}

impl HookEvent {
    pub fn parse(name: &str) -> Option<HookEvent> {
        let n: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        Some(match n.as_str() {
            "sessionstart" => HookEvent::SessionStart,
            "userpromptsubmit" => HookEvent::UserPromptSubmit,
            "posttooluse" => HookEvent::PostToolUse,
            "posttoolusefailure" => HookEvent::PostToolUseFailure,
            "precompact" => HookEvent::PreCompact,
            "stop" => HookEvent::Stop,
            "sessionend" => HookEvent::SessionEnd,
            _ => return None,
        })
    }
}

/// Branch and HEAD commit of a working tree, when the caller could read them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub branch: Option<String>,
    /// Abbreviated commit id.
    pub sha: Option<String>,
}

/// What a mapping needs to know about the project.
pub struct Ctx<'a> {
    /// Project name (folder name of the root).
    pub project: &'a str,
    pub redactor: &'a Redactor,
    /// Turns the path of an edited file into the form that is recorded: relative to the
    /// project root when the file is inside it. Arguments: the `cwd` of the hook input and
    /// the path the tool was given. The native client resolves against the file system;
    /// the server uses [`rel_path_text`].
    pub rel_path: &'a dyn Fn(Option<&str>, &str) -> String,
}

/// String field of a JSON object, `None` when absent or not a string.
pub fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

fn clip(text: String, max: usize) -> String {
    truncate_chars(&text, max).into_owned()
}

/// A tool-use payload.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolEvent {
    FileEdit(FileEditPayload),
    Bash(BashPayload),
    BashFailed(BashFailedPayload),
    Topic(TopicPayload),
}

/// A topic line, in characters.
pub const TOPIC_MAX: usize = 300;

/// The tools of the Claude desktop app in which Claude writes, for the person, what the
/// work is about: the summary that closes a turn, the sentence that opens a task's plan and
/// the name of a chapter. Their names may carry a prefix (a remote session's server name).
pub const TOPIC_TOOLS: [(&str, &str, &str); 3] = [
    ("ccd_turn__wrap_up", "recap", "recap"),
    ("ccd_turn__update_plan", "plan", "intro"),
    ("ccd_session__mark_chapter", "chapter", "title"),
];

/// The topic line a tool call carries, if it is one of [`TOPIC_TOOLS`] with text in it
/// (a plan update that only ticks a step has none).
pub fn topic(tool: &str, tool_input: &Value, ctx: &Ctx) -> Option<TopicPayload> {
    let (_, kind, field) = TOPIC_TOOLS
        .iter()
        .find(|(name, _, _)| tool.starts_with("mcp__") && tool.ends_with(name))?;
    let text = non_empty(str_field(tool_input, field))?;
    Some(TopicPayload {
        kind: kind.to_string(),
        text: clip(ctx.redactor.redact(text), TOPIC_MAX),
        scope: non_empty(str_field(tool_input, "scope")).map(|s| clip(s.to_string(), 40)),
    })
}

fn is_edit_tool(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "NotebookEdit" | "MultiEdit")
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "Bash" | "PowerShell")
}

// ---------------------------------------------------------------------------------------
// Paths as text
// ---------------------------------------------------------------------------------------
//
// The server maps hook input that was produced on another machine, possibly a Windows one,
// so these helpers never touch the file system and treat `\` like `/`.

/// Forward slashes only, no trailing slash (a bare root stays `/` or `C:/`).
pub fn normalize_path_text(path: &str) -> String {
    let mut p = path.trim().replace('\\', "/");
    while p.len() > 1 && p.ends_with('/') && !p.ends_with(":/") {
        p.pop();
    }
    p
}

fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("//")
}

fn is_absolute_text(p: &str) -> bool {
    p.starts_with('/') || is_windows_path(p)
}

/// Resolve `.` and `..` components of a normalised path (text only).
fn squash_dots(p: &str) -> String {
    let lead = if p.starts_with('/') { "/" } else { "" };
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." if out.last().is_some_and(|l| *l != ".." && !l.ends_with(':')) => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    format!("{lead}{}", out.join("/"))
}

/// `Some(rest)` when `path` is `base` or lies below it. Windows paths compare without case.
fn strip_dir_prefix<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base.is_empty() || path.len() < base.len() || !path.is_char_boundary(base.len()) {
        return None;
    }
    let (head, rest) = path.split_at(base.len());
    let same = if is_windows_path(base) {
        head.eq_ignore_ascii_case(base)
    } else {
        head == base
    };
    if !same {
        return None;
    }
    if rest.is_empty() {
        Some("")
    } else if base.ends_with('/') {
        Some(rest)
    } else {
        rest.strip_prefix('/')
    }
}

/// Path of an edited file relative to the project root, with forward slashes, computed
/// from the text of the paths alone. A file outside the root keeps its absolute path, with
/// the home folder (when known) shortened to `~`.
pub fn rel_path_text(root: &str, home: Option<&str>, cwd: Option<&str>, file: &str) -> String {
    let file = normalize_path_text(file);
    let abs = if is_absolute_text(&file) {
        squash_dots(&file)
    } else {
        match cwd.map(normalize_path_text).filter(|c| !c.is_empty()) {
            Some(c) => squash_dots(&format!("{c}/{file}")),
            None => return file,
        }
    };
    let root = normalize_path_text(root);
    if let Some(rel) = strip_dir_prefix(&abs, &root)
        && !rel.is_empty()
    {
        return rel.to_string();
    }
    if let Some(home) = home.map(normalize_path_text).filter(|h| h.len() > 1)
        && let Some(rest) = strip_dir_prefix(&abs, &home)
    {
        return if rest.is_empty() { "~".to_string() } else { format!("~/{rest}") };
    }
    abs
}

/// Last component of a path given as text (`/work/shop-api` and `C:\work\shop-api` both
/// give `shop-api`). `None` for a bare root or an empty string.
pub fn base_name(path: &str) -> Option<String> {
    let p = normalize_path_text(path);
    let name = p.rsplit('/').next().unwrap_or("").trim();
    (!name.is_empty() && !name.ends_with(':')).then(|| name.to_string())
}

/// The project folder a session belongs to, from the folder Claude Code reported
/// (`CLAUDE_PROJECT_DIR`, or the `cwd` of the hook input). A session that runs in a
/// worktree Claude Code created (`<repo>/.claude/worktrees/<name>`) belongs to `<repo>`.
pub fn project_root_text(dir: &str) -> String {
    let p = normalize_path_text(dir);
    match p.find("/.claude/worktrees/") {
        Some(idx) if idx > 0 => p[..idx].to_string(),
        _ => p,
    }
}

/// Home folder of the machine the hook ran on, read off `transcript_path`
/// (`<home>/.claude/projects/...`). `None` when the transcript lives elsewhere.
pub fn home_from_transcript(input: &Value) -> Option<String> {
    let t = normalize_path_text(str_field(input, "transcript_path")?);
    let idx = t.find("/.claude/projects/")?;
    (idx > 0).then(|| t[..idx].to_string())
}

/// Home folder guessed from the text of a path below it (`/home/<user>`, `/Users/<user>`,
/// `C:/Users/<user>`), for input that carries no `transcript_path` (an imported transcript).
pub fn home_from_path_text(path: &str) -> Option<String> {
    let p = normalize_path_text(path);
    let (lead, rest) = if let Some(rest) = p.strip_prefix("/home/") {
        ("/home/".to_string(), rest)
    } else if let Some(rest) = p.strip_prefix("/Users/") {
        ("/Users/".to_string(), rest)
    } else if is_windows_path(&p) && p.len() > 3 && p[2..].to_ascii_lowercase().starts_with("/users/") {
        (p[..9].to_string(), &p[9..])
    } else {
        return None;
    };
    let user = rest.split('/').next().filter(|u| !u.is_empty())?;
    Some(format!("{lead}{user}"))
}

/// SessionStart -> `session_start`.
pub fn session_start(input: &Value, ctx: &Ctx, head: &Head, is_git: bool) -> SessionStartPayload {
    SessionStartPayload {
        source: non_empty(str_field(input, "source")).unwrap_or("unknown").to_string(),
        project: ctx.project.to_string(),
        git_root_name: is_git.then(|| ctx.project.to_string()),
        branch: head.branch.as_deref().map(|b| ctx.redactor.redact(b)),
        head_sha: head.sha.clone(),
        model: non_empty(str_field(input, "model")).map(String::from),
    }
}

/// UserPromptSubmit -> `prompt`. `None` for an empty prompt. Harness blocks above the typed
/// text are left out.
pub fn prompt(input: &Value, ctx: &Ctx) -> Option<PromptPayload> {
    let text = non_empty(str_field(input, "prompt"))?;
    // A task, message, report or notification another session or Claude Code delivered:
    // stored as what it says and who sent it, so its wrapping neither uses up the length
    // limit nor shows in the journal.
    if let Some(d) = crate::delivered_message::read(text) {
        return Some(PromptPayload {
            text: clip(ctx.redactor.redact(&d.text), PROMPT_MAX),
            from: Some(PromptFrom {
                kind: d.kind.to_string(),
                name: d.name.map(|n| clip(ctx.redactor.redact(&n), SENDER_MAX)),
            }),
        });
    }
    // Blocks the harness put above the typed text (`<system-reminder>…`) would use up the
    // length limit and hide what was asked. A prompt that is nothing but blocks stays as
    // it is: deciding that it is not a prompt is up to the caller.
    let text = match crate::prompt_topic::strip_leading_blocks(text) {
        Some(typed) if !typed.is_empty() => typed,
        _ => text,
    };
    Some(PromptPayload {
        text: clip(ctx.redactor.redact(text), PROMPT_MAX),
        from: None,
    })
}

/// Text a shell tool printed: `stdout` and `stderr` of the documented object shape, or the
/// string itself when the response is a plain string (documented for failed calls).
fn shell_output(response: Option<&Value>) -> String {
    match response {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(map)) => {
            let mut out = String::new();
            for key in ["stdout", "stderr", "output"] {
                if let Some(s) = map.get(key).and_then(Value::as_str)
                    && !s.is_empty()
                {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(s);
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// `Exit code N` on the first line of an error text.
pub fn parse_exit_code(error: &str) -> Option<i64> {
    let first = error.lines().next()?.trim();
    let rest = first.strip_prefix("Exit code")?.trim_start_matches(':').trim();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    digits.parse().ok()
}

fn failed_payload(command_raw: &str, command: String, error: &str, interrupted: bool, ctx: &Ctx) -> BashFailedPayload {
    let exit_code = parse_exit_code(error);
    let runner = test_commands::detect(command_raw);
    let summary = runner
        .map(|r| test_commands::summarize(Some(r), error))
        .and_then(|t| t.summary)
        .filter(|_| !interrupted);
    let first_line = summary.or_else(|| {
        error
            .lines()
            .skip(if exit_code.is_some() { 1 } else { 0 })
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(String::from)
    });
    let first_line = match (first_line, interrupted) {
        (Some(l), _) => Some(l),
        (None, true) => Some("interrupted".to_string()),
        (None, false) => None,
    };
    BashFailedPayload {
        command,
        exit_code,
        error_first_line: first_line.map(|l| clip(ctx.redactor.redact(&l), ERROR_LINE_MAX)),
        is_test: runner.is_some(),
    }
}

fn is_commit_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// True when a shell command runs a git subcommand that prints `[branch sha] subject`
/// lines for the commits it creates.
fn makes_commits(command: &str) -> bool {
    let mut words = command.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'));
    let mut after_git = false;
    words.any(|w| {
        if w == "git" || w.ends_with("/git") || w == "git.exe" {
            after_git = true;
            return false;
        }
        after_git && matches!(w, "commit" | "cherry-pick" | "revert" | "merge" | "am")
    })
}

/// Commits a shell command reported, read from git's own summary lines in its output:
/// `[feat/login 1a2b3c4] subject`, `[main (root-commit) 1a2b3c4] subject`,
/// `[detached HEAD 1a2b3c4] subject`. Returns the branch of the last such line (`None`
/// for a detached HEAD) and the commits in order.
///
/// This is what the raw hook route has instead of a local `git log`: it only sees commits
/// made by a command Claude ran, and only when git printed its summary (not with `-q`).
pub fn commits_from_output(command: &str, output: &str) -> (Option<String>, Vec<Commit>) {
    let mut branch = None;
    let mut commits: Vec<Commit> = Vec::new();
    if !makes_commits(command) {
        return (branch, commits);
    }
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else { continue };
        let Some((head, subject)) = rest.split_once("] ") else { continue };
        let head = head.replace("(root-commit)", "");
        let Some((name, sha)) = head.trim().rsplit_once(' ') else {
            continue;
        };
        if !is_commit_sha(sha) {
            continue;
        }
        let name = name.trim();
        branch = (!name.is_empty() && name != "detached HEAD").then(|| name.to_string());
        if !commits.iter().any(|c| c.sha == sha) && commits.len() < MAX_COMMITS_PER_COMMAND {
            commits.push(Commit {
                sha: sha.to_string(),
                subject: subject.trim().to_string(),
            });
        }
    }
    if commits.is_empty() {
        branch = None;
    }
    (branch, commits)
}

/// PostToolUse -> `file_edit` or `bash` (or `bash_failed` when the response is an error
/// string). `None` for tools we do not record.
pub fn post_tool_use(input: &Value, ctx: &Ctx) -> Option<ToolEvent> {
    let tool = str_field(input, "tool_name")?;
    let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
    if let Some(t) = topic(tool, tool_input, ctx) {
        return Some(ToolEvent::Topic(t));
    }
    if is_edit_tool(tool) {
        let file = ["file_path", "notebook_path", "path"]
            .iter()
            .find_map(|k| non_empty(str_field(tool_input, k)))?;
        let cwd = non_empty(str_field(input, "cwd"));
        return Some(ToolEvent::FileEdit(FileEditPayload {
            tool: tool.to_string(),
            path: ctx.redactor.redact(&(ctx.rel_path)(cwd, file)),
            agent: non_empty(str_field(input, "agent_id")).is_some(),
        }));
    }
    if is_shell_tool(tool) {
        let raw = non_empty(str_field(tool_input, "command"))?;
        let command = clip(ctx.redactor.redact_command(raw), COMMAND_MAX);
        let response = input.get("tool_response");
        let output = shell_output(response);
        // A failed call can reach PostToolUse with the error text as a string.
        if matches!(response, Some(Value::String(_))) && parse_exit_code(&output).is_some_and(|c| c != 0) {
            return Some(ToolEvent::BashFailed(failed_payload(raw, command, &output, false, ctx)));
        }
        let interrupted = response
            .and_then(|r| r.get("interrupted"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let test = test_commands::detect(raw).map(|runner| {
            let mut t = test_commands::summarize(Some(runner), &output);
            if interrupted && t.summary.is_none() {
                t.status = "unknown".into();
            }
            t.summary = t.summary.map(|s| ctx.redactor.redact(&s));
            t
        });
        let (branch, commits) = commits_from_output(raw, &output);
        return Some(ToolEvent::Bash(BashPayload {
            command,
            description: non_empty(str_field(tool_input, "description")).map(|d| clip(ctx.redactor.redact(d), DESCRIPTION_MAX)),
            test,
            branch: branch.map(|b| ctx.redactor.redact(&b)),
            commits: commits
                .into_iter()
                .map(|c| Commit {
                    sha: c.sha,
                    subject: clip(ctx.redactor.redact(&c.subject), DESCRIPTION_MAX),
                })
                .collect(),
        }));
    }
    None
}

/// PostToolUseFailure -> `bash_failed`. Failures of other tools are not recorded.
pub fn post_tool_use_failure(input: &Value, ctx: &Ctx) -> Option<ToolEvent> {
    let tool = str_field(input, "tool_name")?;
    if !is_shell_tool(tool) {
        return None;
    }
    let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
    let raw = non_empty(str_field(tool_input, "command"))?;
    let command = clip(ctx.redactor.redact_command(raw), COMMAND_MAX);
    let error = str_field(input, "error").unwrap_or("");
    let interrupted = input.get("is_interrupt").and_then(Value::as_bool).unwrap_or(false);
    Some(ToolEvent::BashFailed(failed_payload(raw, command, error, interrupted, ctx)))
}

/// Stop -> `stop`. Git facts are collected by the caller.
pub fn stop(input: &Value, ctx: &Ctx, head: &Head, git_status: Vec<GitStatusEntry>, commits: Vec<Commit>) -> StopPayload {
    StopPayload {
        last_assistant_message: non_empty(str_field(input, "last_assistant_message"))
            .map(|m| clip(ctx.redactor.redact(m), LAST_MESSAGE_MAX)),
        git_status: git_status
            .into_iter()
            .map(|g| GitStatusEntry {
                path: ctx.redactor.redact(&g.path),
                status: g.status,
            })
            .collect(),
        commits: commits
            .into_iter()
            .map(|c| Commit {
                sha: c.sha,
                subject: clip(ctx.redactor.redact(&c.subject), DESCRIPTION_MAX),
            })
            .collect(),
        head_sha: head.sha.clone(),
    }
}

/// SessionEnd -> `session_end`.
pub fn session_end(input: &Value) -> SessionEndPayload {
    SessionEndPayload {
        reason: non_empty(str_field(input, "reason")).map(String::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn redactor() -> Redactor {
        Redactor::new::<&str>(&[]).0
    }

    fn with_ctx<T>(f: impl FnOnce(&Ctx) -> T) -> T {
        let r = redactor();
        let rel = |cwd: Option<&str>, file: &str| rel_path_text("/work/shop-api", Some("/home/u"), cwd, file);
        let ctx = Ctx {
            project: "shop-api",
            redactor: &r,
            rel_path: &rel,
        };
        f(&ctx)
    }

    // The samples below follow the examples in the hooks reference
    // (https://code.claude.com/docs/en/hooks), with realistic values filled in.

    #[test]
    fn event_names_are_parsed_leniently() {
        assert_eq!(HookEvent::parse("SessionStart"), Some(HookEvent::SessionStart));
        assert_eq!(HookEvent::parse("post-tool-use"), Some(HookEvent::PostToolUse));
        assert_eq!(HookEvent::parse("PostToolUseFailure"), Some(HookEvent::PostToolUseFailure));
        assert_eq!(HookEvent::parse("precompact"), Some(HookEvent::PreCompact));
        assert_eq!(HookEvent::parse("SubagentStop"), None);
    }

    #[test]
    fn session_start_sample() {
        let input = json!({
            "session_id": "00893aaf-19fa-41d2-8238-13269b9b3ca0",
            "transcript_path": "/home/u/.claude/projects/-work-shop-api/00893aaf.jsonl",
            "cwd": "/work/shop-api",
            "hook_event_name": "SessionStart",
            "source": "startup",
            "model": "claude-opus-5"
        });
        let head = Head {
            branch: Some("feat/login".into()),
            sha: Some("aaa1111222".into()),
        };
        let p = with_ctx(|ctx| session_start(&input, ctx, &head, true));
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"source": "startup", "project": "shop-api", "git_root_name": "shop-api",
                   "branch": "feat/login", "head_sha": "aaa1111222", "model": "claude-opus-5"})
        );
        // Without git and without the optional fields.
        let p = with_ctx(|ctx| session_start(&json!({"hook_event_name": "SessionStart"}), ctx, &Head::default(), false));
        assert_eq!(p.source, "unknown");
        assert_eq!(p.git_root_name, None);
        assert_eq!(p.model, None);
    }

    #[test]
    fn prompt_sample_is_redacted_and_truncated() {
        let input = json!({
            "session_id": "abc123", "cwd": "/work/shop-api", "permission_mode": "default",
            "hook_event_name": "UserPromptSubmit",
            "prompt": "로그인 5회 실패 시 잠금 추가해줘. 토큰은 sk-abcdefghijklmnopqrstuvwxyz012345 야"
        });
        let p = with_ctx(|ctx| prompt(&input, ctx)).unwrap();
        assert!(p.text.starts_with("로그인 5회 실패 시 잠금 추가해줘"));
        assert!(!p.text.contains("sk-abcdefghijklmnop"), "{}", p.text);
        assert!(p.text.contains("[REDACTED]"));

        let long = json!({"prompt": "가".repeat(2000)});
        let p = with_ctx(|ctx| prompt(&long, ctx)).unwrap();
        assert_eq!(p.text.chars().count(), PROMPT_MAX + 1, "500 characters plus the ellipsis");

        assert!(with_ctx(|ctx| prompt(&json!({"prompt": "   "}), ctx)).is_none());
        assert!(with_ctx(|ctx| prompt(&json!({"prompt": 42}), ctx)).is_none());
        assert!(with_ctx(|ctx| prompt(&json!({}), ctx)).is_none());
    }

    #[test]
    fn app_tools_that_say_what_the_work_is_about_become_topics() {
        let call = |name: &str, input: Value| {
            with_ctx(|ctx| post_tool_use(&json!({"tool_name": name, "tool_input": input, "tool_use_id": "t1"}), ctx))
        };
        assert_eq!(
            call(
                "mcp__ccd_turn__wrap_up",
                json!({"recap": "숨기기를 올렸어요.", "ask": "커밋할까요?"})
            ),
            Some(ToolEvent::Topic(TopicPayload {
                kind: "recap".into(),
                text: "숨기기를 올렸어요.".into(),
                scope: None,
            }))
        );
        assert_eq!(
            call(
                "mcp__ccd_turn__update_plan",
                json!({"intro": "링크를 고칠게요.", "items": [], "scope": "first_task"})
            ),
            Some(ToolEvent::Topic(TopicPayload {
                kind: "plan".into(),
                text: "링크를 고칠게요.".into(),
                scope: Some("first_task".into()),
            }))
        );
        assert!(matches!(
            call("mcp__ccd_session__mark_chapter", json!({"title": "검증"})),
            Some(ToolEvent::Topic(TopicPayload { kind, .. })) if kind == "chapter"
        ));
        // A plan update that only ticks a step, and other tools, say nothing.
        assert_eq!(call("mcp__ccd_turn__update_plan", json!({"advance": true})), None);
        assert_eq!(call("mcp__other__wrap_up", json!({"recap": "x"})), None);
        assert_eq!(call("wrap_up", json!({"recap": "x"})), None);
        // Secrets are redacted.
        let secret = call(
            "mcp__ccd_turn__wrap_up",
            json!({"recap": "토큰 sk-abcdefghijklmnopqrstuvwxyz012345 넣었어요"}),
        );
        assert!(matches!(secret, Some(ToolEvent::Topic(t)) if t.text.contains("[REDACTED]")));
    }

    #[test]
    fn a_delivered_prompt_is_stored_as_what_it_says_and_who_sent_it() {
        // The wrapping would use up the length limit: the note comes after a long preamble.
        let preamble = "The server wrote this line. ".repeat(30);
        let relay = format!(
            "<relay from=\"coordinator\" session=\"s1\" reason=\"spawn\">\n  {preamble}\n  <cited author=\"user\" at=\"t\">\n    발표자료 디자인 바꿔줘. 토큰은 sk-abcdefghijklmnopqrstuvwxyz012345\n  </cited>\n</relay>"
        );
        let p = with_ctx(|ctx| prompt(&json!({"prompt": relay}), ctx)).unwrap();
        assert!(p.text.starts_with("발표자료 디자인 바꿔줘."), "{}", p.text);
        assert!(p.text.contains("[REDACTED]") && !p.text.contains("sk-abcdefghijklmnop"));
        assert_eq!(
            p.from,
            Some(PromptFrom {
                kind: "handoff".into(),
                name: Some("coordinator".into()),
            })
        );
        assert_eq!(
            serde_json::to_value(&p).unwrap()["from"],
            json!({"kind": "handoff", "name": "coordinator"})
        );
        // A prompt a person typed has no sender, and none is written out.
        let typed = with_ctx(|ctx| prompt(&json!({"prompt": "로그인 고쳐줘"}), ctx)).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), json!({"text": "로그인 고쳐줘"}));
    }

    #[test]
    fn write_and_edit_samples_record_only_the_path() {
        let write = json!({
            "session_id": "abc123", "cwd": "/work/shop-api", "permission_mode": "default",
            "hook_event_name": "PostToolUse", "tool_name": "Write",
            "tool_input": {"file_path": "/work/shop-api/tests/auth_lock.rs", "content": "SECRET_BODY password=hunter2hunter2"},
            "tool_response": {"filePath": "/work/shop-api/tests/auth_lock.rs", "type": "create"},
            "tool_use_id": "toolu_01ABC123", "duration_ms": 12
        });
        let ev = with_ctx(|ctx| post_tool_use(&write, ctx)).unwrap();
        assert_eq!(
            ev,
            ToolEvent::FileEdit(FileEditPayload {
                tool: "Write".into(),
                path: "tests/auth_lock.rs".into(),
                agent: false
            })
        );
        let text = serde_json::to_string(&match ev {
            ToolEvent::FileEdit(p) => p,
            _ => unreachable!(),
        })
        .unwrap();
        assert!(!text.contains("SECRET_BODY") && !text.contains("hunter2"));

        let edit = json!({
            "hook_event_name": "PostToolUse", "tool_name": "Edit", "cwd": "/work/shop-api/src",
            "agent_id": "def456", "agent_type": "general-purpose",
            "tool_input": {"file_path": "/work/shop-api/src/auth.rs", "old_string": "a", "new_string": "b", "replace_all": false}
        });
        match with_ctx(|ctx| post_tool_use(&edit, ctx)).unwrap() {
            ToolEvent::FileEdit(p) => {
                assert_eq!(p.path, "src/auth.rs");
                assert_eq!(p.tool, "Edit");
                assert!(p.agent, "an edit made inside a sub-agent is marked");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn notebook_edit_and_odd_paths() {
        // The docs do not list NotebookEdit's input; `notebook_path` is what the tool uses.
        let nb = json!({"tool_name": "NotebookEdit", "cwd": "/work/shop-api",
                        "tool_input": {"notebook_path": "/work/shop-api/nb/explore.ipynb", "new_source": "x"}});
        match with_ctx(|ctx| post_tool_use(&nb, ctx)).unwrap() {
            ToolEvent::FileEdit(p) => assert_eq!(p.path, "nb/explore.ipynb"),
            other => panic!("{other:?}"),
        }
        // A relative path is resolved against cwd.
        let rel = json!({"tool_name": "Edit", "cwd": "/work/shop-api/src", "tool_input": {"file_path": "db/mod.rs"}});
        match with_ctx(|ctx| post_tool_use(&rel, ctx)).unwrap() {
            ToolEvent::FileEdit(p) => assert_eq!(p.path, "src/db/mod.rs"),
            other => panic!("{other:?}"),
        }
        // A file outside the project keeps an absolute path.
        let outside = json!({"tool_name": "Write", "tool_input": {"file_path": "/etc/hosts"}});
        match with_ctx(|ctx| post_tool_use(&outside, ctx)).unwrap() {
            ToolEvent::FileEdit(p) => assert_eq!(p.path, "/etc/hosts"),
            other => panic!("{other:?}"),
        }
        // No path at all, or a tool we do not record: nothing.
        assert!(with_ctx(|ctx| post_tool_use(&json!({"tool_name": "Edit", "tool_input": {}}), ctx)).is_none());
        assert!(with_ctx(|ctx| post_tool_use(&json!({"tool_name": "Read", "tool_input": {"file_path": "/x"}}), ctx)).is_none());
        assert!(with_ctx(|ctx| post_tool_use(&json!({"tool_input": {"file_path": "/x"}}), ctx)).is_none());
    }

    #[test]
    fn bash_sample_with_passing_tests() {
        let input = json!({
            "session_id": "abc123", "cwd": "/work/shop-api", "permission_mode": "default",
            "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_input": {"command": "cargo test -p shop-api auth", "description": "Run auth tests", "timeout": 120000, "run_in_background": false},
            "tool_response": {
                "stdout": "running 12 tests\n............\ntest result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s\n",
                "stderr": "   Compiling shop-api v0.1.0\n    Finished `test` profile",
                "interrupted": false, "isImage": false
            },
            "tool_use_id": "toolu_01", "duration_ms": 4187
        });
        let ev = with_ctx(|ctx| post_tool_use(&input, ctx)).unwrap();
        assert_eq!(
            serde_json::to_value(match ev {
                ToolEvent::Bash(p) => p,
                other => panic!("{other:?}"),
            })
            .unwrap(),
            json!({"command": "cargo test -p shop-api auth", "description": "Run auth tests",
                   "test": {"status": "passed", "summary": "test result: ok. 12 passed; 0 failed"}})
        );
    }

    #[test]
    fn bash_sample_plain_command_and_redaction() {
        let input = json!({
            "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_input": {"command": "curl -H 'Authorization: Bearer abcdefghijklmnopqrstuvwxyz' https://api.example.com/v1/users"},
            "tool_response": {"stdout": "{\"password\":\"hunter2\"}", "stderr": "", "interrupted": false, "isImage": false}
        });
        match with_ctx(|ctx| post_tool_use(&input, ctx)).unwrap() {
            ToolEvent::Bash(p) => {
                assert!(!p.command.contains("abcdefghijklmnop"), "{}", p.command);
                assert!(p.command.contains("[REDACTED]"));
                assert_eq!(p.description, None);
                assert_eq!(p.test, None, "not a test command");
                assert!(!serde_json::to_string(&p).unwrap().contains("hunter2"), "output is never recorded");
            }
            other => panic!("{other:?}"),
        }
        // A command touching .env is replaced as a whole.
        let env = json!({"tool_name": "Bash", "tool_input": {"command": "cat .env | grep DB_URL"}, "tool_response": {"stdout": "DB_URL=postgres://u:p@h/db"}});
        match with_ctx(|ctx| post_tool_use(&env, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(p.command, crate::redact::ENV_COMMAND_MARK),
            other => panic!("{other:?}"),
        }
        // A long command is cut to 300 characters.
        let long = json!({"tool_name": "Bash", "tool_input": {"command": format!("echo {}", "x".repeat(1000))}});
        match with_ctx(|ctx| post_tool_use(&long, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(p.command.chars().count(), COMMAND_MAX + 1),
            other => panic!("{other:?}"),
        }
        // No command: nothing to record. PowerShell is treated like Bash.
        assert!(with_ctx(|ctx| post_tool_use(&json!({"tool_name": "Bash", "tool_input": {}}), ctx)).is_none());
        let ps = json!({"tool_name": "PowerShell", "tool_input": {"command": "dotnet test"}, "tool_response": {"stdout": "Passed!  - Failed: 0, Passed: 3, Skipped: 0, Total: 3"}});
        match with_ctx(|ctx| post_tool_use(&ps, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(p.test.unwrap().status, "passed"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn test_command_without_summary_is_unknown() {
        let piped = json!({"tool_name": "Bash", "tool_input": {"command": "npm test > /tmp/out.log 2>&1", "run_in_background": true},
                           "tool_response": {"stdout": "", "stderr": "", "interrupted": false}});
        match with_ctx(|ctx| post_tool_use(&piped, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(
                p.test,
                Some(crate::model::TestResult {
                    status: "unknown".into(),
                    summary: None
                })
            ),
            other => panic!("{other:?}"),
        }
        // A pipeline hides the exit code, so a failing summary still counts as failed.
        let failing = json!({"tool_name": "Bash", "tool_input": {"command": "cargo test 2>&1 | tail -3"},
                             "tool_response": {"stdout": "test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n"}});
        match with_ctx(|ctx| post_tool_use(&failing, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(p.test.unwrap().status, "failed"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn failure_sample() {
        let input = json!({
            "session_id": "abc123", "cwd": "/work/shop-api", "permission_mode": "default",
            "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
            "tool_input": {"command": "npm test", "description": "Run test suite"},
            "tool_use_id": "toolu_01ABC123",
            "error": "Exit code 1\nError: Cannot find module 'express'",
            "is_interrupt": false, "duration_ms": 4187
        });
        let ev = with_ctx(|ctx| post_tool_use_failure(&input, ctx)).unwrap();
        assert_eq!(
            serde_json::to_value(match ev {
                ToolEvent::BashFailed(p) => p,
                other => panic!("{other:?}"),
            })
            .unwrap(),
            json!({"command": "npm test", "exit_code": 1, "error_first_line": "Error: Cannot find module 'express'", "is_test": true})
        );

        // A failing test run: the runner's summary line is the most useful first line.
        let cargo = json!({"tool_name": "Bash", "tool_input": {"command": "cargo test"},
            "error": "Exit code 101\nrunning 5 tests\ntest auth::lock ... FAILED\n\n... [1200 characters truncated] ...\n\ntest result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\nerror: test failed, to rerun pass `--lib`"});
        match with_ctx(|ctx| post_tool_use_failure(&cargo, ctx)).unwrap() {
            ToolEvent::BashFailed(p) => {
                assert_eq!(p.exit_code, Some(101));
                assert!(p.is_test);
                assert_eq!(p.error_first_line.as_deref(), Some("test result: FAILED. 4 passed; 1 failed"));
            }
            other => panic!("{other:?}"),
        }

        // Not a test, no exit-code line, interrupted, other tools.
        let plain = json!({"tool_name": "Bash", "tool_input": {"command": "cargo clippy"}, "error": "Command timed out after 2m 0s"});
        match with_ctx(|ctx| post_tool_use_failure(&plain, ctx)).unwrap() {
            ToolEvent::BashFailed(p) => {
                assert_eq!(p.exit_code, None);
                assert_eq!(p.error_first_line.as_deref(), Some("Command timed out after 2m 0s"));
                assert!(!p.is_test);
            }
            other => panic!("{other:?}"),
        }
        let interrupted = json!({"tool_name": "Bash", "tool_input": {"command": "sleep 100"}, "is_interrupt": true});
        match with_ctx(|ctx| post_tool_use_failure(&interrupted, ctx)).unwrap() {
            ToolEvent::BashFailed(p) => {
                assert_eq!(p.error_first_line.as_deref(), Some("interrupted"))
            }
            other => panic!("{other:?}"),
        }
        let edit_failed = json!({"tool_name": "Edit", "tool_input": {"file_path": "/x"}, "error": "String to replace not found"});
        assert!(with_ctx(|ctx| post_tool_use_failure(&edit_failed, ctx)).is_none());
    }

    #[test]
    fn failed_call_arriving_through_post_tool_use() {
        // "For a failed call, tool_response is the error text as a string."
        let input = json!({"tool_name": "Bash", "tool_input": {"command": "cargo build"},
                           "tool_response": "Exit code 101\nerror[E0425]: cannot find value `x`"});
        match with_ctx(|ctx| post_tool_use(&input, ctx)).unwrap() {
            ToolEvent::BashFailed(p) => {
                assert_eq!(p.exit_code, Some(101));
                assert_eq!(p.error_first_line.as_deref(), Some("error[E0425]: cannot find value `x`"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stop_sample() {
        let input = json!({
            "session_id": "abc123", "cwd": "/work/shop-api", "permission_mode": "default",
            "hook_event_name": "Stop", "stop_hook_active": false,
            "last_assistant_message": "잠금 처리를 추가했습니다. API_KEY=abcd1234efgh5678 는 설정에서 읽습니다.",
            "background_tasks": [], "session_crons": []
        });
        let head = Head {
            branch: Some("feat/login".into()),
            sha: Some("bbb2222333".into()),
        };
        let status = vec![GitStatusEntry {
            path: "src/auth.rs".into(),
            status: "M".into(),
        }];
        let commits = vec![Commit {
            sha: "bbb2222333".into(),
            subject: "feat: 로그인 5회 실패 시 잠금".into(),
        }];
        let p = with_ctx(|ctx| stop(&input, ctx, &head, status, commits));
        let msg = p.last_assistant_message.clone().unwrap();
        assert!(msg.starts_with("잠금 처리를 추가했습니다."));
        assert!(!msg.contains("abcd1234efgh5678"));
        assert_eq!(p.head_sha.as_deref(), Some("bbb2222333"));
        assert_eq!(p.git_status.len(), 1);
        assert_eq!(p.commits[0].subject, "feat: 로그인 5회 실패 시 잠금");

        let long = json!({"last_assistant_message": "나".repeat(9000)});
        let p = with_ctx(|ctx| stop(&long, ctx, &Head::default(), vec![], vec![]));
        assert_eq!(p.last_assistant_message.unwrap().chars().count(), LAST_MESSAGE_MAX + 1);
        let none = with_ctx(|ctx| stop(&json!({}), ctx, &Head::default(), vec![], vec![]));
        assert_eq!(
            serde_json::to_value(&none).unwrap(),
            json!({"last_assistant_message": null, "git_status": [], "commits": [], "head_sha": null})
        );
    }

    #[test]
    fn session_end_sample() {
        let input =
            json!({"session_id": "abc123", "cwd": "/work/shop-api", "hook_event_name": "SessionEnd", "reason": "prompt_input_exit"});
        assert_eq!(session_end(&input).reason.as_deref(), Some("prompt_input_exit"));
        assert_eq!(session_end(&json!({})).reason, None);
        assert_eq!(session_end(&json!({"reason": 3})).reason, None);
    }

    #[test]
    fn exit_code_parsing() {
        assert_eq!(parse_exit_code("Exit code 1\nboom"), Some(1));
        assert_eq!(parse_exit_code("Exit code 127"), Some(127));
        assert_eq!(parse_exit_code("Error: nope"), None);
        assert_eq!(parse_exit_code(""), None);
    }

    #[test]
    fn home_is_guessed_from_a_path() {
        assert_eq!(home_from_path_text("/home/u/work/shop-api").as_deref(), Some("/home/u"));
        assert_eq!(home_from_path_text("/Users/kim/dev").as_deref(), Some("/Users/kim"));
        assert_eq!(home_from_path_text("C:\\Users\\kim\\dev\\x").as_deref(), Some("C:/Users/kim"));
        assert_eq!(home_from_path_text("/srv/app"), None);
        assert_eq!(home_from_path_text("/home/"), None);
    }

    #[test]
    fn paths_are_handled_as_text_for_any_platform() {
        // Unix.
        assert_eq!(
            rel_path_text("/work/shop-api", None, None, "/work/shop-api/src/auth.rs"),
            "src/auth.rs"
        );
        assert_eq!(
            rel_path_text("/work/shop-api/", None, Some("/work/shop-api/src"), "db/mod.rs"),
            "src/db/mod.rs"
        );
        assert_eq!(
            rel_path_text("/work/shop-api", None, Some("/work/shop-api/src"), "../README.md"),
            "README.md"
        );
        assert_eq!(
            rel_path_text("/work/shop-api", None, None, "db/mod.rs"),
            "db/mod.rs",
            "no cwd: kept as given"
        );
        assert_eq!(
            rel_path_text("/work/shop", None, None, "/work/shop-api/a.rs"),
            "/work/shop-api/a.rs",
            "a prefix is not a parent"
        );
        assert_eq!(
            rel_path_text("/work/shop-api", Some("/home/u"), None, "/home/u/notes/todo.md"),
            "~/notes/todo.md"
        );
        assert_eq!(rel_path_text("/work/shop-api", Some("/home/u"), None, "/etc/hosts"), "/etc/hosts");
        // Windows: backslashes, drive letters, no case sensitivity.
        let root = r"C:\Users\Kim\work\shop-api";
        assert_eq!(
            rel_path_text(root, None, None, r"C:\Users\Kim\work\shop-api\src\auth.rs"),
            "src/auth.rs"
        );
        assert_eq!(
            rel_path_text(root, None, None, r"c:\users\kim\WORK\shop-api\src\auth.rs"),
            "src/auth.rs"
        );
        assert_eq!(
            rel_path_text(root, None, Some(r"C:\Users\Kim\work\shop-api\web"), r"src\app.ts"),
            "web/src/app.ts"
        );
        assert_eq!(
            rel_path_text(root, Some(r"C:\Users\Kim"), None, r"C:\Users\Kim\Desktop\memo.txt"),
            "~/Desktop/memo.txt"
        );
        assert_eq!(rel_path_text(root, None, None, r"D:\other\x.rs"), "D:/other/x.rs");
        // Korean folder names.
        assert_eq!(
            rel_path_text("/home/u/작업/가계부", None, None, "/home/u/작업/가계부/src/합계.rs"),
            "src/합계.rs"
        );
    }

    #[test]
    fn project_folder_and_name_from_reported_directories() {
        assert_eq!(base_name("/work/shop-api").as_deref(), Some("shop-api"));
        assert_eq!(base_name("/work/shop-api/").as_deref(), Some("shop-api"));
        assert_eq!(base_name(r"C:\Users\Kim\work\shop-api").as_deref(), Some("shop-api"));
        assert_eq!(base_name("/home/u/작업/가계부").as_deref(), Some("가계부"));
        assert_eq!(base_name("/"), None);
        assert_eq!(base_name("C:\\"), None);
        assert_eq!(base_name(""), None);
        // A worktree Claude Code made belongs to the repository it was made from.
        assert_eq!(project_root_text("/work/shop-api/.claude/worktrees/fix-login"), "/work/shop-api");
        assert_eq!(project_root_text(r"C:\work\shop-api\.claude\worktrees\a\src"), "C:/work/shop-api");
        assert_eq!(project_root_text("/work/shop-api/"), "/work/shop-api");
        assert_eq!(
            home_from_transcript(&json!({"transcript_path": "/home/u/.claude/projects/-work-shop-api/00893aaf.jsonl"})).as_deref(),
            Some("/home/u")
        );
        assert_eq!(
            home_from_transcript(&json!({"transcript_path": r"C:\Users\Kim\.claude\projects\x\y.jsonl"})).as_deref(),
            Some("C:/Users/Kim")
        );
        assert_eq!(
            home_from_transcript(&json!({"transcript_path": "/srv/claude/projects/x.jsonl"})),
            None
        );
        assert_eq!(home_from_transcript(&json!({})), None);
    }

    #[test]
    fn commits_are_read_from_git_output() {
        let out = "[feat/login 1a2b3c4] feat: 로그인 5회 실패 시 잠금\n 2 files changed, 40 insertions(+), 3 deletions(-)\n";
        let (branch, commits) = commits_from_output("git add -A && git commit -m 'feat: 로그인 5회 실패 시 잠금'", out);
        assert_eq!(branch.as_deref(), Some("feat/login"));
        assert_eq!(
            commits,
            vec![Commit {
                sha: "1a2b3c4".into(),
                subject: "feat: 로그인 5회 실패 시 잠금".into()
            }]
        );
        let (branch, commits) = commits_from_output("git commit -m init", "[main (root-commit) 0123abc] init\n 1 file changed\n");
        assert_eq!(
            (branch.as_deref(), commits[0].sha.as_str(), commits[0].subject.as_str()),
            (Some("main"), "0123abc", "init")
        );
        let (branch, commits) = commits_from_output("git commit -m x", "[detached HEAD 89abcde] x\n");
        assert_eq!((branch, commits.len()), (None, 1));
        // Several commits (a cherry-pick of two), each once.
        let (_, commits) = commits_from_output(
            "git cherry-pick a b",
            "[main 1111111] one\n[main 2222222] two\n[main 2222222] two\n",
        );
        assert_eq!(commits.len(), 2);
        // Not a committing command, a quiet commit, text that only looks similar.
        assert!(commits_from_output("git log --oneline", "[main 1a2b3c4] x\n").1.is_empty());
        assert!(commits_from_output("echo commit", "[main 1a2b3c4] x\n").1.is_empty());
        assert!(commits_from_output("git commit -q -m x", "").1.is_empty());
        assert!(
            commits_from_output("git commit -m x", "[INFO] 2026-12-09 done\n[warn nothex1] y\n")
                .1
                .is_empty()
        );
        assert_eq!(
            commits_from_output("git commit -m x", "nothing to commit, working tree clean\n"),
            (None, vec![])
        );
    }

    #[test]
    fn bash_event_carries_commits_only_when_there_are_some() {
        let commit = json!({
            "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_input": {"command": "git commit -am 'fix: 잠금 해제 시간 token=abcdefgh12345678'", "description": "Commit"},
            "tool_response": {"stdout": "[fix/lock 9f8e7d6] fix: 잠금 해제 시간 token=abcdefgh12345678\n 1 file changed, 2 insertions(+)\n", "stderr": "", "interrupted": false}
        });
        match with_ctx(|ctx| post_tool_use(&commit, ctx)).unwrap() {
            ToolEvent::Bash(p) => {
                assert_eq!(p.branch.as_deref(), Some("fix/lock"));
                assert_eq!(p.commits.len(), 1);
                assert_eq!(p.commits[0].sha, "9f8e7d6");
                assert!(p.commits[0].subject.starts_with("fix: 잠금 해제 시간"));
                assert!(!p.commits[0].subject.contains("abcdefgh12345678"), "{}", p.commits[0].subject);
                let v = serde_json::to_value(&p).unwrap();
                assert_eq!(v["commits"][0]["sha"], "9f8e7d6");
            }
            other => panic!("{other:?}"),
        }
        // An ordinary command serialises exactly as before the fields existed.
        let plain = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_response": {"stdout": "a\n"}});
        match with_ctx(|ctx| post_tool_use(&plain, ctx)).unwrap() {
            ToolEvent::Bash(p) => assert_eq!(
                serde_json::to_value(&p).unwrap(),
                json!({"command": "ls", "description": null, "test": null})
            ),
            other => panic!("{other:?}"),
        }
    }
}
