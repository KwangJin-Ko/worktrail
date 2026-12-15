//! Reading a Claude Code session transcript (`<config dir>/projects/<folder>/<session id>.jsonl`)
//! line by line into the things a journal entry is made of.
//!
//! The transcript format is internal to Claude Code and not documented. This reader was
//! written against files produced by Claude Code 2.1.335 and assumes as little as it can:
//! every field is looked up by name and used only when it has the expected type; a line
//! that is not JSON, has no usable time, or is of a kind not listed below is counted and
//! skipped. Nothing here touches the network or the database.
//!
//! What is read:
//! - `user` lines whose content is text typed by a person -> a prompt (slash commands are
//!   rebuilt as `/name args`; harness blocks such as `<system-reminder>` above the typed
//!   text are removed); lines marked as meta, compaction summaries, task notifications,
//!   messages from other agents, lines that hold nothing but harness blocks and the
//!   `[Request interrupted by user]` marker are not prompts;
//! - `attachment` lines of type `queued_command` typed by a person (a message sent while
//!   Claude was working) -> a prompt;
//! - `assistant` lines: `tool_use` blocks are remembered by id; a text block of a message
//!   that ended the turn -> the last assistant message of that turn;
//! - `user` lines with a `tool_result` block -> the outcome of the remembered tool call:
//!   a file edit (Edit, Write, NotebookEdit, MultiEdit) or a shell command (Bash,
//!   PowerShell) with test detection and commits read from its output;
//! - `system` lines with subtype `compact_boundary` -> a compaction;
//! - `custom-title` (`customTitle`), `ai-title` (`aiTitle`) and `agent-name` (`agentName`)
//!   lines -> the session's title. These lines carry no time and are written again and
//!   again; the last one of a kind wins, and a title the person gave (`custom-title`) goes
//!   before a generated one, which goes before the agent name. Only `custom-title` and
//!   `agent-name` were seen in real files; `ai-title` is read on the strength of its name.
//!
//! Lines of a subagent (`isSidechain`) contribute file edits only.
//!
//! What a transcript does not contain: `git status`, the commit at start and end (only the
//! branch name is there), why the session ended, and anything that happened outside Claude
//! Code.

use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use workspace_core::hook_event_mapping::{self as mapping, Ctx, LAST_MESSAGE_MAX, ToolEvent, parse_exit_code, str_field};
use workspace_core::prompt_topic::strip_leading_blocks;
use workspace_core::redact::Redactor;
use workspace_core::text::truncate_chars;
use workspace_core::time::parse_ts;
use workspace_core::{BashFailedPayload, BashPayload, PromptFrom, TopicPayload};

/// One thing read from the transcript, in file order.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub ts: i64,
    pub kind: DraftKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DraftKind {
    /// `text` is already redacted and clipped.
    /// A line Claude wrote about the work (see `TopicPayload`).
    Topic {
        tool_use_id: String,
        payload: TopicPayload,
    },
    Prompt {
        prompt_id: Option<String>,
        uuid: Option<String>,
        text: String,
        /// Who delivered it, when no person typed it.
        from: Option<PromptFrom>,
    },
    /// The path is made relative to the project root by the caller, which knows the root.
    FileEdit {
        tool_use_id: String,
        tool: String,
        cwd: Option<String>,
        file: String,
        agent: bool,
    },
    Bash {
        tool_use_id: String,
        payload: BashPayload,
    },
    BashFailed {
        tool_use_id: String,
        payload: BashFailedPayload,
    },
    Compact {
        uuid: Option<String>,
        trigger: Option<String>,
    },
    /// `message` is already redacted and clipped.
    Stop {
        prompt_id: Option<String>,
        message: String,
    },
}

/// Everything read about one session id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedSession {
    pub session_id: String,
    /// Working directory of the first line of the main conversation (of any line when the
    /// file holds a subagent only).
    pub cwd: Option<String>,
    /// Branch named in the lines, when it is a real name.
    pub git_branch: Option<String>,
    pub model: Option<String>,
    /// Claude Code version that wrote the lines.
    pub version: Option<String>,
    /// Time of the first and last line of the main conversation.
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    /// The session's title (redacted, one line, clipped), when the file names one.
    pub title: Option<String>,
    pub drafts: Vec<Draft>,
    cwd_any: Option<String>,
    current_prompt_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct LineStats {
    /// Non-empty lines seen.
    pub total: u64,
    /// Lines that are not a JSON object.
    pub broken: u64,
    /// Lines longer than the limit, skipped unread.
    pub oversized: u64,
    /// Lines of a kind that carries nothing for the journal, or without a session or time.
    pub ignored: u64,
    /// Lines of the kinds listed in the module documentation.
    pub read: u64,
}

struct PendingTool {
    name: String,
    /// Only the fields the mapping reads (`file_path`, `command`, `description`, ...);
    /// never file contents.
    input: Value,
}

#[derive(Deserialize)]
struct Peek<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Option<Cow<'a, str>>,
}

pub struct TranscriptParser<'r> {
    redactor: &'r Redactor,
    /// Used for lines that carry no `sessionId`.
    fallback_session: Option<String>,
    sessions: Vec<ParsedSession>,
    pending: HashMap<String, PendingTool>,
    /// Title lines by session id. Kept apart from `sessions`: a title alone is not a
    /// session worth reporting.
    titles: HashMap<String, Titles>,
    pub stats: LineStats,
}

/// Longest session title kept.
pub const SESSION_TITLE_MAX: usize = 200;

#[derive(Default)]
struct Titles {
    custom: Option<String>,
    ai: Option<String>,
    agent: Option<String>,
}

fn is_edit_tool(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "NotebookEdit" | "MultiEdit")
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "Bash" | "PowerShell")
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// Text of a content value: a string, or the `text` blocks of a list.
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => {
            let mut out = String::new();
            for b in blocks {
                if str_field(b, "type") == Some("text")
                    && let Some(t) = str_field(b, "text")
                {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(t);
                }
            }
            out
        }
        _ => String::new(),
    }
}

fn tag_inner<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].trim())
}

/// What the person typed, from the text of a `user` line. `None` for text Claude Code put
/// there itself (command output, notifications, reminders, the interruption marker).
fn typed_text(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    // A slash command is stored as <command-name>/x</command-name> ... <command-args>..</command-args>.
    if t.starts_with("<command-") {
        let name = tag_inner(t, "command-name").filter(|n| !n.is_empty())?;
        let args = tag_inner(t, "command-args").unwrap_or("");
        let slash = if name.starts_with('/') { "" } else { "/" };
        return Some(format!("{slash}{name} {args}").trim().to_string());
    }
    // A task, message, report or notification another session or Claude Code delivered:
    // the prompt mapping reads who sent it and what it says.
    if workspace_core::delivered_message::read(t).is_some() {
        return Some(t.to_string());
    }
    // Blocks the harness put above the typed text (a reminder, the file open in the IDE)
    // are not part of the prompt; a line that is nothing but blocks is not a prompt.
    let typed = strip_leading_blocks(t)?;
    if typed.is_empty() || typed.starts_with("[Request interrupted") {
        return None;
    }
    Some(typed.to_string())
}

/// The fields of a tool input the mapping reads.
fn slim_input(input: Option<&Value>) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["file_path", "notebook_path", "path", "command", "description"] {
        if let Some(s) = input.and_then(|i| str_field(i, key)) {
            out.insert(key.to_string(), Value::String(s.to_string()));
        }
    }
    Value::Object(out)
}

impl<'r> TranscriptParser<'r> {
    pub fn new(redactor: &'r Redactor, fallback_session: Option<String>) -> TranscriptParser<'r> {
        TranscriptParser {
            redactor,
            fallback_session,
            sessions: Vec::new(),
            pending: HashMap::new(),
            titles: HashMap::new(),
            stats: LineStats::default(),
        }
    }

    /// A line that was too long to buffer.
    pub fn skip_oversized(&mut self) {
        self.stats.total += 1;
        self.stats.oversized += 1;
    }

    fn session(&mut self, id: &str) -> &mut ParsedSession {
        // A file holds one session, seldom a few: a linear search is the cheapest map.
        let idx = match self.sessions.iter().position(|s| s.session_id == id) {
            Some(i) => i,
            None => {
                self.sessions.push(ParsedSession {
                    session_id: id.to_string(),
                    ..Default::default()
                });
                self.sessions.len() - 1
            }
        };
        &mut self.sessions[idx]
    }

    /// Feed one line (without its line break).
    pub fn feed(&mut self, line: &[u8]) {
        let line = line.trim_ascii();
        if line.is_empty() {
            return;
        }
        self.stats.total += 1;
        // First pass: only the kind, without building the whole line (most of a transcript
        // is request logs and snapshots that carry nothing for the journal).
        let kind = match serde_json::from_slice::<Peek>(line) {
            Ok(p) => p.kind.map(|k| k.into_owned()),
            Err(_) => {
                self.stats.broken += 1;
                return;
            }
        };
        let kind = kind.as_deref().unwrap_or("");
        if let Some(field) = match kind {
            "custom-title" => Some("customTitle"),
            "ai-title" => Some("aiTitle"),
            "agent-name" => Some("agentName"),
            _ => None,
        } {
            self.title_line(kind, field, line);
            return;
        }
        if !matches!(kind, "user" | "assistant" | "system" | "attachment") {
            self.stats.ignored += 1;
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            self.stats.broken += 1;
            return;
        };
        let session_id = non_empty(str_field(&v, "sessionId"))
            .map(String::from)
            .or_else(|| self.fallback_session.clone());
        let ts = str_field(&v, "timestamp").and_then(parse_ts);
        let (Some(session_id), Some(ts)) = (session_id, ts) else {
            self.stats.ignored += 1;
            return;
        };
        self.stats.read += 1;

        let sidechain = flag(&v, "isSidechain");
        let cwd = non_empty(str_field(&v, "cwd")).map(String::from);
        {
            let acc = self.session(&session_id);
            if acc.cwd_any.is_none() {
                acc.cwd_any = cwd.clone();
            }
            if acc.version.is_none() {
                acc.version = non_empty(str_field(&v, "version")).map(String::from);
            }
            if !sidechain {
                if acc.cwd.is_none() {
                    acc.cwd = cwd.clone();
                }
                if acc.git_branch.is_none() {
                    // `HEAD` stands for "no branch" (not a repository, or detached).
                    acc.git_branch = non_empty(str_field(&v, "gitBranch")).filter(|b| *b != "HEAD").map(String::from);
                }
                acc.first_ts = Some(acc.first_ts.map_or(ts, |t| t.min(ts)));
                acc.last_ts = Some(acc.last_ts.map_or(ts, |t| t.max(ts)));
            }
        }

        match kind {
            "user" => self.user_line(&session_id, ts, sidechain, cwd, &v),
            "assistant" => self.assistant_line(&session_id, ts, sidechain, &v),
            "system" => {
                if !sidechain && str_field(&v, "subtype") == Some("compact_boundary") {
                    let trigger = v.get("compactMetadata").and_then(|m| str_field(m, "trigger")).map(String::from);
                    let uuid = str_field(&v, "uuid").map(String::from);
                    self.session(&session_id).drafts.push(Draft {
                        ts,
                        kind: DraftKind::Compact { uuid, trigger },
                    });
                }
            }
            "attachment" => {
                let Some(a) = v.get("attachment") else { return };
                let human = a.get("origin").and_then(|o| str_field(o, "kind")) == Some("human");
                if sidechain || !human || str_field(a, "type") != Some("queued_command") || flag(a, "isMeta") {
                    return;
                }
                let uuid = str_field(a, "source_uuid").or_else(|| str_field(&v, "uuid")).map(String::from);
                self.push_prompt(&session_id, ts, None, uuid, &content_text(a.get("prompt")));
            }
            _ => {}
        }
    }

    /// A line that names the session. It has a session id but no time.
    fn title_line(&mut self, kind: &str, field: &str, line: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            self.stats.broken += 1;
            return;
        };
        let session_id = non_empty(str_field(&v, "sessionId"))
            .map(String::from)
            .or_else(|| self.fallback_session.clone());
        let title = non_empty(str_field(&v, field)).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "));
        let (Some(session_id), Some(title)) = (session_id, title) else {
            self.stats.ignored += 1;
            return;
        };
        self.stats.read += 1;
        let title = truncate_chars(&self.redactor.redact(&title), SESSION_TITLE_MAX).into_owned();
        let titles = self.titles.entry(session_id).or_default();
        match kind {
            "custom-title" => titles.custom = Some(title),
            "ai-title" => titles.ai = Some(title),
            _ => titles.agent = Some(title),
        }
    }

    fn push_prompt(&mut self, session_id: &str, ts: i64, prompt_id: Option<String>, uuid: Option<String>, raw: &str) {
        let Some(text) = typed_text(raw) else { return };
        let rel = |_: Option<&str>, f: &str| f.to_string();
        let ctx = Ctx {
            project: "",
            redactor: self.redactor,
            rel_path: &rel,
        };
        if let Some(p) = mapping::prompt(&json!({"prompt": text}), &ctx) {
            self.session(session_id).drafts.push(Draft {
                ts,
                kind: DraftKind::Prompt {
                    prompt_id,
                    uuid,
                    text: p.text,
                    from: p.from,
                },
            });
        }
    }

    fn assistant_line(&mut self, session_id: &str, ts: i64, sidechain: bool, v: &Value) {
        if flag(v, "isApiErrorMessage") {
            return;
        }
        let Some(message) = v.get("message") else { return };
        if !sidechain && let Some(model) = non_empty(str_field(message, "model")).filter(|m| !m.starts_with('<')) {
            let acc = self.session(session_id);
            if acc.model.is_none() {
                acc.model = Some(model.to_string());
            }
        }
        let Some(blocks) = message.get("content").and_then(Value::as_array) else {
            return;
        };
        for b in blocks {
            if str_field(b, "type") != Some("tool_use") {
                continue;
            }
            let (Some(id), Some(name)) = (non_empty(str_field(b, "id")), str_field(b, "name")) else {
                continue;
            };
            if !sidechain {
                let rel = |_: Option<&str>, f: &str| f.to_string();
                let ctx = Ctx {
                    project: "",
                    redactor: self.redactor,
                    rel_path: &rel,
                };
                if let Some(payload) = mapping::topic(name, b.get("input").unwrap_or(&Value::Null), &ctx) {
                    self.session(session_id).drafts.push(Draft {
                        ts,
                        kind: DraftKind::Topic {
                            tool_use_id: id.to_string(),
                            payload,
                        },
                    });
                    continue;
                }
            }
            if is_edit_tool(name) || (is_shell_tool(name) && !sidechain) {
                self.pending.insert(
                    id.to_string(),
                    PendingTool {
                        name: name.to_string(),
                        input: slim_input(b.get("input")),
                    },
                );
            }
        }
        // The text of a message that ended the turn is what the Stop hook reports as the
        // last assistant message.
        let ended_turn = matches!(str_field(message, "stop_reason"), Some("end_turn" | "stop_sequence"));
        if ended_turn && !sidechain {
            let text = content_text(message.get("content"));
            let text = text.trim();
            if !text.is_empty() {
                let message = truncate_chars(&self.redactor.redact(text), LAST_MESSAGE_MAX).into_owned();
                let acc = self.session(session_id);
                let prompt_id = acc.current_prompt_id.clone();
                acc.drafts.push(Draft {
                    ts,
                    kind: DraftKind::Stop { prompt_id, message },
                });
            }
        }
    }

    fn user_line(&mut self, session_id: &str, ts: i64, sidechain: bool, cwd: Option<String>, v: &Value) {
        let prompt_id = non_empty(str_field(v, "promptId")).map(String::from);
        // Lines Claude Code wrote for itself (a compaction summary, a reminder) do not
        // start a new prompt.
        if !sidechain && prompt_id.is_some() && !flag(v, "isMeta") && !flag(v, "isCompactSummary") {
            self.session(session_id).current_prompt_id = prompt_id.clone();
        }
        let content = v.get("message").and_then(|m| m.get("content"));
        let results: Vec<&Value> = content
            .and_then(Value::as_array)
            .map(|blocks| blocks.iter().filter(|b| str_field(b, "type") == Some("tool_result")).collect())
            .unwrap_or_default();

        if results.is_empty() {
            let from_person = v.get("origin").and_then(|o| str_field(o, "kind")).is_none_or(|k| k == "human");
            let skip = sidechain
                || !from_person
                || flag(v, "isMeta")
                || flag(v, "isCompactSummary")
                || flag(v, "isVisibleInTranscriptOnly")
                || str_field(v, "promptSource") == Some("system");
            if !skip {
                let uuid = str_field(v, "uuid").map(String::from);
                self.push_prompt(session_id, ts, prompt_id, uuid, &content_text(content));
            }
            return;
        }

        let single = results.len() == 1;
        for block in results {
            let Some(id) = non_empty(str_field(block, "tool_use_id")) else {
                continue;
            };
            let Some(tool) = self.pending.remove(id) else { continue };
            let failed = flag(block, "is_error");
            if is_edit_tool(&tool.name) {
                // A failed edit changed nothing.
                let file = ["file_path", "notebook_path", "path"]
                    .iter()
                    .find_map(|k| non_empty(str_field(&tool.input, k)));
                if let (false, Some(file)) = (failed, file) {
                    let kind = DraftKind::FileEdit {
                        tool_use_id: id.to_string(),
                        tool: tool.name.clone(),
                        cwd: cwd.clone(),
                        file: file.to_string(),
                        agent: sidechain,
                    };
                    self.session(session_id).drafts.push(Draft { ts, kind });
                }
                continue;
            }
            // A shell command.
            let text = content_text(block.get("content"));
            let rel = |_: Option<&str>, f: &str| f.to_string();
            let ctx = Ctx {
                project: "",
                redactor: self.redactor,
                rel_path: &rel,
            };
            let mapped = if failed {
                // An error without an exit code is a call that never ran (refused by the
                // person or by a hook); the hooks do not report those either.
                if parse_exit_code(&text).is_none() && !text.trim_start().starts_with("Command timed out") {
                    continue;
                }
                mapping::post_tool_use_failure(&json!({"tool_name": tool.name, "tool_input": tool.input, "error": text}), &ctx)
            } else {
                // The structured result (stdout, stderr, interrupted) when the line has it.
                let response = match v.get("toolUseResult") {
                    Some(r @ Value::Object(_)) if single => r.clone(),
                    _ => Value::String(text),
                };
                mapping::post_tool_use(
                    &json!({"tool_name": tool.name, "tool_input": tool.input, "tool_response": response}),
                    &ctx,
                )
            };
            let kind = match mapped {
                Some(ToolEvent::Bash(payload)) => DraftKind::Bash {
                    tool_use_id: id.to_string(),
                    payload,
                },
                Some(ToolEvent::BashFailed(payload)) => DraftKind::BashFailed {
                    tool_use_id: id.to_string(),
                    payload,
                },
                _ => continue,
            };
            self.session(session_id).drafts.push(Draft { ts, kind });
        }
    }

    /// The sessions found, in order of first appearance.
    pub fn finish(self) -> (Vec<ParsedSession>, LineStats) {
        let mut sessions = self.sessions;
        let mut titles = self.titles;
        for s in &mut sessions {
            if s.cwd.is_none() {
                s.cwd = s.cwd_any.take();
            }
            s.drafts.sort_by_key(|d| d.ts);
            if let Some(t) = titles.remove(&s.session_id) {
                s.title = t.custom.or(t.ai).or(t.agent);
            }
        }
        (sessions, self.stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &[Value]) -> (Vec<ParsedSession>, LineStats) {
        let redactor = Redactor::new::<&str>(&[]).0;
        let mut p = TranscriptParser::new(&redactor, None);
        for l in lines {
            p.feed(l.to_string().as_bytes());
        }
        p.finish()
    }

    fn base(kind: &str, ts: &str) -> Value {
        json!({"type": kind, "sessionId": "s1", "timestamp": ts, "isSidechain": false, "cwd": "/home/u/work/shop-api",
               "gitBranch": "feat/login", "version": "2.1.335", "uuid": format!("u-{ts}")})
    }

    fn with(mut v: Value, extra: Value) -> Value {
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        v
    }

    #[test]
    fn typed_text_keeps_what_a_person_wrote() {
        assert_eq!(typed_text("  로그인 고쳐줘 ").as_deref(), Some("로그인 고쳐줘"));
        assert_eq!(
            typed_text(
                "<command-name>/wrap</command-name>\n<command-message>wrap</command-message>\n<command-args>오늘 작업</command-args>"
            )
            .as_deref(),
            Some("/wrap 오늘 작업")
        );
        assert_eq!(
            typed_text("<command-message>x</command-message><command-name>review</command-name>").as_deref(),
            Some("/review")
        );
        assert_eq!(typed_text("<local-command-stdout>done</local-command-stdout>"), None);
        // A notification Claude Code delivered is kept for the prompt mapping to read.
        assert_eq!(
            typed_text("<task-notification><task-id>1</task-id></task-notification>").as_deref(),
            Some("<task-notification><task-id>1</task-id></task-notification>")
        );
        assert_eq!(typed_text("   "), None);
        // Harness text is not a prompt; what a person typed below it is.
        assert_eq!(typed_text("<system-reminder>\nToday is Monday.\n</system-reminder>"), None);
        assert_eq!(
            typed_text("<system-reminder>mentions <command-name> in passing</system-reminder>"),
            None
        );
        assert_eq!(
            typed_text("<system-reminder>context</system-reminder>\n<ide_opened_file>a.rs</ide_opened_file>\n정렬 바꿔줘").as_deref(),
            Some("정렬 바꿔줘")
        );
        assert_eq!(typed_text("<bash-input>ls</bash-input>\n<bash-stdout>a</bash-stdout>"), None);
        assert_eq!(typed_text("[Request interrupted by user]"), None);
        assert_eq!(typed_text("[Request interrupted by user for tool use]"), None);
        assert_eq!(typed_text("<T> 제네릭 설명해줘").as_deref(), Some("<T> 제네릭 설명해줘"));
    }

    #[test]
    fn prompts_tools_and_turn_ends_are_read() {
        let lines = vec![
            json!({"type": "session-owner", "sessionId": "s1", "accountUuid": "x"}),
            with(
                base("user", "2026-12-07T01:00:00.000Z"),
                json!({"promptId": "p-1", "message": {"role": "user", "content": "로그인 잠금 추가"}}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:05.000Z"),
                json!({"message": {"model": "claude-x", "stop_reason": "tool_use", "content": [
                    {"type": "tool_use", "id": "toolu_edit", "name": "Edit", "input": {"file_path": "/home/u/work/shop-api/src/auth.rs", "old_string": "SECRET-OLD", "new_string": "SECRET-NEW"}}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:06.000Z"),
                json!({"promptId": "p-1", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_edit", "content": "updated"}]},
                       "toolUseResult": {"filePath": "/home/u/work/shop-api/src/auth.rs", "oldString": "SECRET-OLD"}}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:10.000Z"),
                json!({"message": {"stop_reason": "tool_use", "content": [
                    {"type": "tool_use", "id": "toolu_test", "name": "Bash", "input": {"command": "cargo test auth", "description": "run tests"}}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:20.000Z"),
                json!({"promptId": "p-1", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_test", "is_error": true,
                       "content": "Exit code 101\ntest result: FAILED. 3 passed; 1 failed; 0 ignored"}]}, "toolUseResult": "Error: Exit code 101"}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:30.000Z"),
                json!({"message": {"stop_reason": "tool_use", "content": [
                    {"type": "tool_use", "id": "toolu_test2", "name": "Bash", "input": {"command": "cargo test auth"}}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:40.000Z"),
                json!({"promptId": "p-1", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_test2", "is_error": false, "content": "ok"}]},
                       "toolUseResult": {"stdout": "test result: ok. 4 passed; 0 failed; 0 ignored", "stderr": "", "interrupted": false}}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:50.000Z"),
                json!({"message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "잠금 처리를 넣었습니다."}]}}),
            ),
        ];
        let (sessions, stats) = parse(&lines);
        assert_eq!(stats.total, 9);
        assert_eq!(stats.ignored, 1);
        assert_eq!(stats.read, 8);
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!(s.cwd.as_deref(), Some("/home/u/work/shop-api"));
        assert_eq!(s.git_branch.as_deref(), Some("feat/login"));
        assert_eq!(s.model.as_deref(), Some("claude-x"));
        assert_eq!(s.version.as_deref(), Some("2.1.335"));
        assert_eq!(s.first_ts, parse_ts("2026-12-07T01:00:00Z"));
        assert_eq!(s.last_ts, parse_ts("2026-12-07T01:00:50Z"));
        let kinds: Vec<&str> = s
            .drafts
            .iter()
            .map(|d| match &d.kind {
                DraftKind::Prompt { .. } => "prompt",
                DraftKind::Topic { .. } => "topic",
                DraftKind::FileEdit { .. } => "edit",
                DraftKind::Bash { .. } => "bash",
                DraftKind::BashFailed { .. } => "bash_failed",
                DraftKind::Compact { .. } => "compact",
                DraftKind::Stop { .. } => "stop",
            })
            .collect();
        assert_eq!(kinds, vec!["prompt", "edit", "bash_failed", "bash", "stop"]);
        match &s.drafts[1].kind {
            DraftKind::FileEdit {
                tool_use_id, file, agent, ..
            } => {
                assert_eq!(tool_use_id, "toolu_edit");
                assert_eq!(file, "/home/u/work/shop-api/src/auth.rs");
                assert!(!agent);
            }
            other => panic!("{other:?}"),
        }
        match &s.drafts[2].kind {
            DraftKind::BashFailed { payload, .. } => {
                assert_eq!(payload.exit_code, Some(101));
                assert!(payload.is_test);
            }
            other => panic!("{other:?}"),
        }
        match &s.drafts[3].kind {
            DraftKind::Bash { payload, .. } => {
                assert_eq!(payload.test.as_ref().unwrap().status, "passed");
                assert_eq!(payload.description, None);
            }
            other => panic!("{other:?}"),
        }
        match &s.drafts[4].kind {
            DraftKind::Stop { prompt_id, message } => {
                assert_eq!(prompt_id.as_deref(), Some("p-1"));
                assert_eq!(message, "잠금 처리를 넣었습니다.");
            }
            other => panic!("{other:?}"),
        }
        // Nothing of the edit's strings is kept anywhere.
        assert!(!format!("{:?}", s.drafts).contains("SECRET"));
    }

    #[test]
    fn lines_that_are_not_prompts_or_did_not_run_are_left_out() {
        let lines = vec![
            with(
                base("user", "2026-12-07T01:00:00.000Z"),
                json!({"isMeta": true, "message": {"content": "<system-reminder>x</system-reminder>"}}),
            ),
            with(
                base("user", "2026-12-07T01:00:01.000Z"),
                json!({"isCompactSummary": true, "message": {"content": "요약"}}),
            ),
            with(
                base("user", "2026-12-07T01:00:02.000Z"),
                json!({"origin": {"kind": "task-notification"}, "message": {"content": "끝남"}}),
            ),
            with(
                base("user", "2026-12-07T01:00:03.000Z"),
                json!({"promptSource": "system", "message": {"content": "시스템"}}),
            ),
            with(
                base("user", "2026-12-07T01:00:04.000Z"),
                json!({"message": {"content": "<local-command-stdout>ok</local-command-stdout>"}}),
            ),
            with(
                base("user", "2026-12-07T01:00:05.000Z"),
                json!({"isSidechain": true, "agentId": "a1", "message": {"content": "하위 작업 지시"}}),
            ),
            // A refused command and a failed edit.
            with(
                base("assistant", "2026-12-07T01:00:06.000Z"),
                json!({"message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "rm -rf x"}},
                    {"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "a.rs"}}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:07.000Z"),
                json!({"message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "Permission for this tool use was denied"},
                    {"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": "String to replace not found"}]}}),
            ),
            // A subagent: its commands are not read, its edits are.
            with(
                base("assistant", "2026-12-07T01:00:08.000Z"),
                json!({"isSidechain": true, "agentId": "a1", "message": {"stop_reason": "end_turn", "content": [
                    {"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "ls"}},
                    {"type": "tool_use", "id": "t4", "name": "Write", "input": {"file_path": "b.rs", "content": "big"}},
                    {"type": "text", "text": "하위 작업 끝"}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:09.000Z"),
                json!({"isSidechain": true, "agentId": "a1", "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t3", "content": "x"},
                    {"type": "tool_result", "tool_use_id": "t4", "content": "written"}]}}),
            ),
            // A person's message queued while Claude was working, and a compaction.
            with(
                base("attachment", "2026-12-07T01:00:10.000Z"),
                json!({"attachment": {"type": "queued_command", "origin": {"kind": "human"}, "prompt": "이것도 봐줘", "source_uuid": "q-1"}}),
            ),
            with(
                base("attachment", "2026-12-07T01:00:11.000Z"),
                json!({"attachment": {"type": "queued_command", "origin": {"kind": "task-notification"}, "prompt": "알림"}}),
            ),
            with(
                base("system", "2026-12-07T01:00:12.000Z"),
                json!({"subtype": "compact_boundary", "compactMetadata": {"trigger": "auto"}}),
            ),
            with(base("system", "2026-12-07T01:00:13.000Z"), json!({"subtype": "stop_hook_summary"})),
            with(
                base("assistant", "2026-12-07T01:00:14.000Z"),
                json!({"isApiErrorMessage": true, "message": {"stop_reason": "stop_sequence", "content": [{"type": "text", "text": "API Error"}]}}),
            ),
        ];
        let (sessions, _) = parse(&lines);
        let s = &sessions[0];
        assert_eq!(s.drafts.len(), 3, "{:?}", s.drafts);
        assert!(matches!(&s.drafts[0].kind, DraftKind::FileEdit { file, agent: true, .. } if file == "b.rs"));
        assert!(
            matches!(&s.drafts[1].kind, DraftKind::Prompt { text, prompt_id: None, uuid: Some(u), .. } if text == "이것도 봐줘" && u == "q-1")
        );
        assert!(matches!(&s.drafts[2].kind, DraftKind::Compact { trigger: Some(t), .. } if t == "auto"));
        // The first and last time come from the main conversation only.
        assert_eq!(s.first_ts, parse_ts("2026-12-07T01:00:00Z"));
        assert_eq!(s.last_ts, parse_ts("2026-12-07T01:00:14Z"));
    }

    #[test]
    fn broken_and_odd_lines_do_not_stop_the_reader() {
        let redactor = Redactor::new::<&str>(&[]).0;
        let mut p = TranscriptParser::new(&redactor, None);
        p.feed(b"");
        p.feed(b"   ");
        p.feed(
            b"{\"type\": \"user\", \"sessionId\": \"s1\", \"timestamp\": \"2026-12-07T01:00:00Z\", \"message\": {\"content\": \"cut off",
        );
        p.feed(b"not json at all");
        p.feed(b"[1, 2, 3]");
        p.feed(b"{\"type\": 5}");
        p.feed(b"{\"no_type\": true}");
        // Every field has an unexpected type.
        p.feed(br#"{"type": "user", "sessionId": 7, "timestamp": "2026-12-07T01:00:00Z"}"#);
        p.feed(br#"{"type": "user", "sessionId": "s1", "timestamp": 12}"#);
        p.feed(br#"{"type": "user", "sessionId": "s1", "timestamp": "2026-12-07T01:00:01Z", "isSidechain": "yes", "cwd": 3, "message": "text", "promptId": {}}"#);
        p.feed(br#"{"type": "assistant", "sessionId": "s1", "timestamp": "2026-12-07T01:00:02Z", "message": {"content": [1, "x", {"type": "tool_use"}, {"type": "tool_use", "id": "t", "name": 4}]}}"#);
        p.feed(br#"{"type": "user", "sessionId": "s1", "timestamp": "2026-12-07T01:00:03Z", "message": {"content": [{"type": "tool_result"}, {"type": "tool_result", "tool_use_id": "nobody"}]}}"#);
        p.feed(br#"{"type": "attachment", "sessionId": "s1", "timestamp": "2026-12-07T01:00:04Z", "attachment": "x"}"#);
        p.feed(
            r#"{"type": "user", "sessionId": "s1", "timestamp": "2026-12-07T01:00:05Z", "message": {"content": "살아남은 프롬프트"}}"#
                .as_bytes(),
        );
        p.skip_oversized();
        let (sessions, stats) = p.finish();
        assert_eq!(stats.total, 13);
        assert_eq!(stats.broken, 4);
        assert_eq!(stats.oversized, 1);
        assert_eq!(stats.ignored, 3);
        assert_eq!(stats.read, 5);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].drafts.len(), 1);
        assert!(matches!(&sessions[0].drafts[0].kind, DraftKind::Prompt { text, .. } if text == "살아남은 프롬프트"));
    }

    #[test]
    fn what_claude_wrote_about_the_work_is_read_from_app_tool_calls() {
        let redactor = Redactor::new::<&str>(&[]).0;
        let mut p = TranscriptParser::new(&redactor, None);
        p.feed(r#"{"type": "assistant", "sessionId": "s1", "timestamp": "2026-12-07T01:00:00Z", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "mcp__ccd_turn__update_plan", "input": {"intro": "링크를 고칠게요.", "scope": "first_task", "items": []}}, {"type": "tool_use", "id": "t2", "name": "mcp__ccd_turn__update_plan", "input": {"advance": true}}]}}"#.as_bytes());
        p.feed(r#"{"type": "assistant", "sessionId": "s1", "isSidechain": true, "timestamp": "2026-12-07T01:00:01Z", "message": {"content": [{"type": "tool_use", "id": "t3", "name": "mcp__ccd_turn__wrap_up", "input": {"recap": "서브에이전트"}}]}}"#.as_bytes());
        p.feed(r#"{"type": "assistant", "sessionId": "s1", "timestamp": "2026-12-07T01:00:02Z", "message": {"content": [{"type": "tool_use", "id": "t4", "name": "mcp__ccd_turn__wrap_up", "input": {"recap": "링크를 고쳤어요."}}]}}"#.as_bytes());
        let (sessions, _) = p.finish();
        let topics: Vec<(&str, &str, &str)> = sessions[0]
            .drafts
            .iter()
            .filter_map(|d| match &d.kind {
                DraftKind::Topic { tool_use_id, payload } => Some((tool_use_id.as_str(), payload.kind.as_str(), payload.text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            topics,
            vec![("t1", "plan", "링크를 고칠게요."), ("t4", "recap", "링크를 고쳤어요.")]
        );
    }

    #[test]
    fn lines_without_a_session_id_use_the_given_one_and_sessions_are_kept_apart() {
        let redactor = Redactor::new::<&str>(&[]).0;
        let mut p = TranscriptParser::new(&redactor, Some("given".into()));
        p.feed(r#"{"type": "user", "timestamp": "2026-12-07T01:00:00Z", "message": {"content": "첫째"}}"#.as_bytes());
        p.feed(r#"{"type": "user", "sessionId": "other", "timestamp": "2026-12-07T01:00:01Z", "message": {"content": "둘째"}}"#.as_bytes());
        let (sessions, _) = p.finish();
        assert_eq!(
            sessions.iter().map(|s| s.session_id.as_str()).collect::<Vec<_>>(),
            vec!["given", "other"]
        );
        assert_eq!(sessions[0].drafts.len(), 1);
        assert_eq!(sessions[1].drafts.len(), 1);
    }

    #[test]
    fn secrets_in_prompts_commands_and_messages_are_redacted() {
        let secret = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGhIjKlMnOpQrStUvWxYz";
        let lines = vec![
            with(
                base("user", "2026-12-07T01:00:00.000Z"),
                json!({"promptId": "p", "message": {"content": format!("키는 {secret} 야")}}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:01.000Z"),
                json!({"message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": format!("curl -H 'x-api-key: {secret}' https://example.com")}}]}}),
            ),
            with(
                base("user", "2026-12-07T01:00:02.000Z"),
                json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": format!("echo {secret}")}]}}),
            ),
            with(
                base("assistant", "2026-12-07T01:00:03.000Z"),
                json!({"message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": format!("{secret} 를 썼습니다")}]}}),
            ),
        ];
        let (sessions, _) = parse(&lines);
        assert_eq!(sessions[0].drafts.len(), 3);
        assert!(
            !format!("{:?}", sessions[0].drafts).contains("AbCdEfGh"),
            "{:?}",
            sessions[0].drafts
        );
    }

    #[test]
    fn the_session_title_is_read_from_title_lines() {
        let prompt = |sid: &str| {
            let mut v = with(
                base("user", "2026-12-07T01:00:00.000Z"),
                json!({"promptId": "p-1", "message": {"role": "user", "content": "로그인 잠금 추가"}}),
            );
            v["sessionId"] = json!(sid);
            v
        };
        let lines = vec![
            // Title lines carry no time and come before, between and after the other lines.
            json!({"type": "agent-name", "agentName": "agent name", "sessionId": "s1"}),
            json!({"type": "custom-title", "customTitle": "처음 제목", "sessionId": "s1"}),
            prompt("s1"),
            json!({"type": "ai-title", "aiTitle": "generated", "sessionId": "s1"}),
            json!({"type": "custom-title", "customTitle": "  로그인   잠금\n작업  ", "sessionId": "s1"}),
            json!({"type": "agent-name", "agentName": "later agent name", "sessionId": "s1"}),
            // Unusable title lines.
            json!({"type": "custom-title", "customTitle": "   ", "sessionId": "s1"}),
            json!({"type": "custom-title", "customTitle": 7, "sessionId": "s1"}),
            json!({"type": "custom-title", "customTitle": "no session"}),
            // A generated title when the person gave none; the agent name when there is neither.
            prompt("s2"),
            json!({"type": "agent-name", "agentName": "s2 agent", "sessionId": "s2"}),
            json!({"type": "ai-title", "aiTitle": "s2 generated", "sessionId": "s2"}),
            prompt("s3"),
            json!({"type": "agent-name", "agentName": "s3 agent", "sessionId": "s3"}),
            prompt("s4"),
            // A title without any other line of that session is not a session.
            json!({"type": "custom-title", "customTitle": "title only", "sessionId": "s5"}),
        ];
        let (sessions, stats) = parse(&lines);
        let titles: Vec<(&str, Option<&str>)> = sessions.iter().map(|s| (s.session_id.as_str(), s.title.as_deref())).collect();
        assert_eq!(
            titles,
            vec![
                ("s1", Some("로그인 잠금 작업")),
                ("s2", Some("s2 generated")),
                ("s3", Some("s3 agent")),
                ("s4", None)
            ]
        );
        assert_eq!(stats.ignored, 3);
        assert_eq!(stats.read, 4 + 9);
        // The title adds nothing to the drafts or the times of the session.
        assert_eq!(sessions[0].drafts.len(), 1);
        assert_eq!(sessions[0].first_ts, sessions[0].last_ts);

        let long = "가".repeat(SESSION_TITLE_MAX + 50);
        let (sessions, _) = parse(&[
            prompt("s1"),
            json!({"type": "custom-title", "customTitle": long, "sessionId": "s1"}),
        ]);
        assert_eq!(sessions[0].title.as_ref().unwrap().chars().count(), SESSION_TITLE_MAX + 1);
    }
}
