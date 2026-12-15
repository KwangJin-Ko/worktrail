//! `worktrail-hook hook <Event>`: the path Claude Code runs on every hook event.
//!
//! Order of work, cheapest first:
//! 1. parse stdin (tolerantly), find the event name;
//! 2. read the allow-list; leave at once when the session is not in an enabled project;
//! 3. map the input to contract events, redact, truncate;
//! 4. append to the session's outbox file (one write);
//! 5. SessionStart / Stop / SessionEnd: start a detached flush;
//! 6. SessionStart: print a few lines of context that tell Claude how the journal of this
//!    project is written (`narrative.session_hint`);
//! 7. Stop: only in the opt-in modes `auto` / `nudge`, decide whether to ask for a
//!    narrative and print the hook output. In the default mode Stop prints nothing.
//!
//! No network here. Nothing is printed except the outputs of steps 6 and 7. Errors go to
//! the log file and the process still exits 0.

use crate::config::{Config, NarrativeMode, Projects};
use crate::event_mapping::{self, Ctx, HookEvent, ToolEvent, str_field};
use crate::git;
use crate::narrative;
use crate::outbox::{self, Outbox, SessionMeta};
use crate::paths::Dirs;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use workspace_core::redact::Redactor;
use workspace_core::{SessionEvent, event_kind};

/// Budget for git in the SessionStart hook (branch fallback and the dirty-file baseline).
const START_GIT_BUDGET: Duration = Duration::from_millis(1000);
/// Budget for `git status` plus `git log` in the Stop hook (design 7.2: 2 seconds).
const STOP_GIT_BUDGET: Duration = Duration::from_millis(2000);

/// What the detached flush should work on.
#[derive(Clone, Debug, PartialEq)]
pub enum FlushTarget {
    All,
    Session(String),
}

/// Environment of one hook run. Everything that comes from the process environment is
/// passed in, so tests can run the whole path in-process.
pub struct HookEnv<'a> {
    pub dirs: &'a Dirs,
    /// `CLAUDE_PROJECT_DIR`: the project root the session was started in.
    pub project_dir: Option<PathBuf>,
    /// `CLAUDE_CODE_SESSION_ID`, used only when the input has no `session_id`.
    pub env_session_id: Option<String>,
    /// Current time in epoch milliseconds.
    pub now_ms: i64,
    /// Starts the detached flush; a no-op in unit tests.
    pub spawn_flush: &'a dyn Fn(FlushTarget),
}

/// What a hook run did (for tests and `--debug`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HookOutcome {
    /// JSON to print on stdout (SessionStart hint, or the Stop request of an opt-in mode).
    pub stdout: Option<String>,
    /// Kinds of the events appended to the outbox.
    pub recorded: Vec<String>,
    /// Why nothing was recorded, when that is the case.
    pub skipped: Option<&'static str>,
}

fn skipped(reason: &'static str) -> HookOutcome {
    HookOutcome {
        skipped: Some(reason),
        ..Default::default()
    }
}

/// Find the enabled project of this hook call: the session's project folder first, then the
/// current working directory reported in the input.
fn resolve_project(projects: &Projects, env: &HookEnv, input: &Value) -> Option<(PathBuf, String)> {
    let cwd = str_field(input, "cwd")
        .filter(|c| !c.is_empty())
        .map(PathBuf::from);
    let candidates = [env.project_dir.clone(), cwd];
    candidates
        .iter()
        .flatten()
        .find_map(|dir| projects.find_resolving(dir))
        .map(|p| (PathBuf::from(&p.root), p.name.clone()))
}

fn event(kind: &str, ts_ms: i64, payload: impl serde::Serialize) -> SessionEvent {
    SessionEvent::new(kind, ts_ms, payload)
}

/// Handle one hook call. `event_arg` is the event name from the command line; the
/// `hook_event_name` field of the input wins when both are present and known.
pub fn run(env: &HookEnv, event_arg: Option<&str>, stdin: &[u8]) -> HookOutcome {
    let dirs = env.dirs;
    let input: Value = if stdin.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        match serde_json::from_slice(stdin) {
            Ok(v) => v,
            Err(e) => {
                crate::log::log(dirs, "hook", &format!("unreadable hook input: {e}"));
                Value::Null
            }
        }
    };
    let Some(hook_event) = str_field(&input, "hook_event_name")
        .and_then(HookEvent::parse)
        .or_else(|| event_arg.and_then(HookEvent::parse))
    else {
        return skipped("unknown event");
    };

    let (projects, projects_err) = Projects::load(dirs);
    if let Some(e) = projects_err {
        crate::log::log(dirs, "hook", &e);
    }
    if projects.projects.is_empty() {
        return skipped("no project enabled");
    }
    let Some((root, project)) = resolve_project(&projects, env, &input) else {
        return skipped("project not enabled");
    };
    let Some(session_id) = str_field(&input, "session_id")
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| env.env_session_id.clone().filter(|s| !s.is_empty()))
    else {
        crate::log::log(dirs, "hook", "hook input has no session_id");
        return skipped("no session id");
    };
    if outbox::encode_name(&session_id).is_none() || session_id.contains('#') {
        crate::log::log(
            dirs,
            "hook",
            "session id cannot be used (too long or contains '#')",
        );
        return skipped("unusable session id");
    }
    if outbox::is_paused(dirs, &session_id) {
        return skipped("session paused");
    }

    let (cfg, cfg_err) = Config::load(dirs);
    if let Some(e) = cfg_err {
        crate::log::log(dirs, "hook", &e);
    }
    let (redactor, pattern_errors) = Redactor::new(&cfg.redact_patterns);
    for e in pattern_errors {
        crate::log::log(dirs, "hook", &format!("redact pattern skipped: {e}"));
    }
    let rel_path =
        |cwd: Option<&str>, file: &str| event_mapping::rel_path(&root, cwd.map(Path::new), file);
    let ctx = Ctx {
        project: &project,
        redactor: &redactor,
        rel_path: &rel_path,
    };
    let ob = Outbox::new(dirs);
    let now = env.now_ms;
    let is_git = root.join(".git").exists();
    let mut events: Vec<SessionEvent> = Vec::with_capacity(2);
    let known_session = ob.exists(&session_id);

    // A session we see for the first time through another event (the plugin or the project
    // was enabled mid-session): record a start so the entry gets its project and branch.
    if !known_session && hook_event != HookEvent::SessionStart {
        let head = git::read_head(&root);
        write_meta(dirs, &ob, &session_id, &root, &project, now, &head, None);
        let mut p = event_mapping::session_start(&Value::Null, &ctx, &head, is_git);
        p.source = "mid_session".into();
        events.push(event(event_kind::SESSION_START, now - 1, p));
    }

    let mut after: Option<FlushTarget> = None;
    let mut is_stop = false;
    let is_start = hook_event == HookEvent::SessionStart;
    match hook_event {
        HookEvent::SessionStart => {
            let deadline = Instant::now() + START_GIT_BUDGET;
            let head = if is_git {
                git::head(&root, deadline)
            } else {
                git::Head::default()
            };
            if !known_session || ob.read_meta(&session_id).is_none() {
                let baseline = if is_git {
                    git::status(&root, deadline).map(|s| s.into_iter().map(|e| e.path).collect())
                } else {
                    None
                };
                write_meta(
                    dirs,
                    &ob,
                    &session_id,
                    &root,
                    &project,
                    now,
                    &head,
                    baseline,
                );
            }
            events.push(event(
                event_kind::SESSION_START,
                now,
                event_mapping::session_start(&input, &ctx, &head, is_git),
            ));
            // Also sends what earlier, interrupted sessions left behind.
            after = Some(FlushTarget::All);
        }
        HookEvent::UserPromptSubmit => {
            if let Some(p) = event_mapping::prompt(&input, &ctx) {
                events.push(event(event_kind::PROMPT, now, p));
            }
        }
        HookEvent::PostToolUse => match event_mapping::post_tool_use(&input, &ctx) {
            Some(ToolEvent::FileEdit(p)) => events.push(event(event_kind::FILE_EDIT, now, p)),
            Some(ToolEvent::Bash(p)) => events.push(event(event_kind::BASH, now, p)),
            Some(ToolEvent::BashFailed(p)) => events.push(event(event_kind::BASH_FAILED, now, p)),
            Some(ToolEvent::Topic(p)) => events.push(event(event_kind::TOPIC, now, p)),
            None => {}
        },
        HookEvent::PostToolUseFailure => {
            if let Some(ToolEvent::BashFailed(p)) =
                event_mapping::post_tool_use_failure(&input, &ctx)
            {
                events.push(event(event_kind::BASH_FAILED, now, p));
            }
        }
        HookEvent::PreCompact => {
            events.push(event(event_kind::COMPACT, now, serde_json::json!({})))
        }
        HookEvent::Stop => {
            let meta = ob.read_meta(&session_id).unwrap_or_default();
            let deadline = Instant::now() + STOP_GIT_BUDGET;
            let (head, status, commits) = if is_git {
                let head = git::head(&root, deadline);
                let mut status = git::status(&root, deadline).unwrap_or_default();
                if let Some(baseline) = &meta.baseline_dirty {
                    status.retain(|s| !baseline.contains(&s.path));
                }
                let commits = if head.sha.is_some() && head.sha != meta.start_sha {
                    git::commits_since(&root, meta.start_sha.as_deref(), deadline)
                } else {
                    Vec::new()
                };
                (head, status, commits)
            } else {
                (git::Head::default(), Vec::new(), Vec::new())
            };
            events.push(event(
                event_kind::STOP,
                now,
                event_mapping::stop(&input, &ctx, &head, status, commits),
            ));
            after = Some(FlushTarget::Session(session_id.clone()));
            is_stop = true;
        }
        HookEvent::SessionEnd => {
            events.push(event(
                event_kind::SESSION_END,
                now,
                event_mapping::session_end(&input),
            ));
            after = Some(FlushTarget::Session(session_id.clone()));
        }
    }

    let mut outcome = HookOutcome::default();
    if !events.is_empty() {
        match ob.append(&session_id, &events) {
            Ok(()) => outcome.recorded = events.iter().map(|e| e.kind.clone()).collect(),
            Err(e) => {
                crate::log::log(
                    dirs,
                    "hook",
                    &format!("append failed for {session_id}: {e}"),
                );
                outcome.skipped = Some("append failed");
            }
        }
    }
    if let Some(target) = after
        && cfg.endpoint().is_some()
    {
        (env.spawn_flush)(target);
    }
    if is_start && cfg.narrative.session_hint && outcome.skipped.is_none() {
        // Every start counts (startup, resume, clear, compact): after a compaction the
        // earlier hint is gone from the context, and the session id may be a new one.
        outcome.stdout =
            Some(narrative::session_start_output(cfg.narrative_mode(), &session_id).to_string());
    }
    if is_stop {
        outcome.stdout = narrative_request(&ob, &cfg, &session_id, &input, now);
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
fn write_meta(
    dirs: &Dirs,
    ob: &Outbox,
    session_id: &str,
    root: &Path,
    project: &str,
    now: i64,
    head: &git::Head,
    baseline: Option<Vec<String>>,
) {
    let meta = SessionMeta {
        session_id: session_id.to_string(),
        root: root.to_string_lossy().to_string(),
        project: project.to_string(),
        started_at: workspace_core::time::fmt_ts(now),
        start_sha: head.sha.clone(),
        baseline_dirty: baseline,
    };
    if let Err(e) = ob.write_meta(&meta) {
        crate::log::log(
            dirs,
            "hook",
            &format!("meta write failed for {session_id}: {e}"),
        );
    }
}

/// Stop hook output of the opt-in modes (`auto`, `nudge`). The default mode never asks.
fn narrative_request(
    ob: &Outbox,
    cfg: &Config,
    session_id: &str,
    input: &Value,
    now: i64,
) -> Option<String> {
    let mode = cfg.narrative_mode();
    if mode == NarrativeMode::Manual {
        return None;
    }
    let stop_hook_active = input
        .get("stop_hook_active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if stop_hook_active {
        return None;
    }
    let activity = narrative::scan(&ob.read_events(session_id));
    let mut state = ob.read_narrative_state(session_id);
    if !narrative::should_request(
        mode,
        cfg.narrative.interval_minutes,
        stop_hook_active,
        &activity,
        state.last_request_ms,
        now,
    ) {
        return None;
    }
    let out = narrative::hook_output(mode, &cfg.narrative.mechanism, session_id, &activity)?;
    state.last_request_ms = Some(now);
    state.requests += 1;
    // If the state cannot be saved we would ask on every stop: better not to ask at all.
    ob.write_narrative_state(session_id, &state).ok()?;
    Some(out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbox::testutil;
    use serde_json::json;
    use std::cell::RefCell;

    struct Fixture {
        dirs: Dirs,
        root: PathBuf,
        flushes: RefCell<Vec<FlushTarget>>,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let base = testutil::scratch(name);
            let root = base.join("proj");
            std::fs::create_dir_all(&root).unwrap();
            let root = crate::paths::canonical(&root);
            let dirs = Dirs::at(base.join("config"), base.join("state"));
            let mut p = Projects::default();
            p.enable(&root, "2026-12-09T00:00:00.000Z");
            p.save(&dirs).unwrap();
            Fixture {
                dirs,
                root,
                flushes: RefCell::new(Vec::new()),
            }
        }

        /// Opt in to a Stop-hook mode (the default is `manual`: nothing on Stop).
        fn set_mode(&self, mode: &str) {
            let (mut cfg, _) = Config::load(&self.dirs);
            cfg.narrative.mode = mode.into();
            cfg.save(&self.dirs).unwrap();
        }

        fn login(&self) {
            let cfg = Config {
                server: Some("http://127.0.0.1:9".into()),
                token: Some("wt_test".into()),
                ..Default::default()
            };
            cfg.save(&self.dirs).unwrap();
        }

        fn run_at(&self, event: &str, mut input: Value, now_ms: i64) -> HookOutcome {
            if input.get("cwd").is_none() {
                input["cwd"] = json!(self.root.to_string_lossy());
            }
            input["hook_event_name"] = json!(event);
            let spawn = |t: FlushTarget| self.flushes.borrow_mut().push(t);
            let env = HookEnv {
                dirs: &self.dirs,
                project_dir: None,
                env_session_id: None,
                now_ms,
                spawn_flush: &spawn,
            };
            run(
                &env,
                Some(event),
                serde_json::to_vec(&input).unwrap().as_slice(),
            )
        }

        fn events(&self, session: &str) -> Vec<SessionEvent> {
            Outbox::new(&self.dirs).read_events(session)
        }
    }

    const T0: i64 = 1_797_000_000_000;
    const MIN: i64 = 60_000;

    #[test]
    fn disabled_project_records_nothing() {
        let f = Fixture::new("hook-disabled");
        let out = f.run_at(
            "UserPromptSubmit",
            json!({"session_id": "s", "cwd": "/somewhere/else", "prompt": "hi"}),
            T0,
        );
        assert_eq!(out.skipped, Some("project not enabled"));
        assert!(out.stdout.is_none());
        assert!(
            !f.dirs.state.exists(),
            "nothing is written for a project that is not enabled"
        );

        // An empty allow-list short-circuits before anything else.
        Projects::default().save(&f.dirs).unwrap();
        let cwd = f.root.to_string_lossy().to_string();
        let out = f.run_at(
            "UserPromptSubmit",
            json!({"session_id": "s", "cwd": cwd, "prompt": "hi"}),
            T0,
        );
        assert_eq!(out.skipped, Some("no project enabled"));
    }

    #[test]
    fn project_dir_from_environment_enables_a_session_that_changed_directory() {
        let f = Fixture::new("hook-projectdir");
        let spawn = |_t: FlushTarget| {};
        let env = HookEnv {
            dirs: &f.dirs,
            project_dir: Some(f.root.clone()),
            env_session_id: Some("env-session".into()),
            now_ms: T0,
            spawn_flush: &spawn,
        };
        // cwd is elsewhere and the input lacks session_id: both come from the environment.
        let input = json!({"hook_event_name": "UserPromptSubmit", "cwd": "/tmp", "prompt": "계속"});
        let out = run(&env, None, input.to_string().as_bytes());
        assert_eq!(out.recorded, vec!["session_start", "prompt"]);
        assert_eq!(f.events("env-session").len(), 2);
    }

    #[test]
    fn subdirectory_of_enabled_project_is_recorded() {
        let f = Fixture::new("hook-subdir");
        let sub = f.root.join("src/deep");
        std::fs::create_dir_all(&sub).unwrap();
        let out = f.run_at(
            "PreCompact",
            json!({"session_id": "s", "cwd": sub.to_string_lossy(), "trigger": "auto"}),
            T0,
        );
        assert_eq!(out.recorded, vec!["session_start", "compact"]);
    }

    #[test]
    fn full_session_is_mapped_in_order() {
        let f = Fixture::new("hook-session");
        f.login();
        let s = "00893aaf-19fa-41d2-8238-13269b9b3ca0";
        let file = f.root.join("src/auth.rs").to_string_lossy().to_string();

        let out = f.run_at(
            "SessionStart",
            json!({"session_id": s, "source": "startup", "model": "claude-opus-5"}),
            T0,
        );
        assert_eq!(out.recorded, vec!["session_start"]);
        assert_eq!(f.flushes.borrow().as_slice(), &[FlushTarget::All]);
        let hint: Value = serde_json::from_str(out.stdout.as_deref().unwrap()).unwrap();
        assert_eq!(hint["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert!(
            hint["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .contains(s)
        );

        let out = f.run_at(
            "UserPromptSubmit",
            json!({"session_id": s, "prompt": "로그인 잠금 추가"}),
            T0 + 1000,
        );
        assert!(out.stdout.is_none(), "a prompt hook prints nothing");
        f.run_at(
            "PostToolUse",
            json!({"session_id": s, "tool_name": "Edit", "tool_input": {"file_path": file, "old_string": "a", "new_string": "b"}}),
            T0 + 2000,
        );
        f.run_at(
            "PostToolUse",
            json!({"session_id": s, "tool_name": "Bash", "tool_input": {"command": "cargo test"},
                   "tool_response": {"stdout": "test result: ok. 3 passed; 0 failed; 0 ignored\n", "stderr": ""}}),
            T0 + 3000,
        );
        f.run_at(
            "PostToolUseFailure",
            json!({"session_id": s, "tool_name": "Bash", "tool_input": {"command": "cargo clippy"}, "error": "Exit code 101\nerror: unused"}),
            T0 + 4000,
        );
        // Tools we do not record leave no trace.
        let out = f.run_at(
            "PostToolUse",
            json!({"session_id": s, "tool_name": "Read", "tool_input": {"file_path": file}}),
            T0 + 4500,
        );
        assert!(out.recorded.is_empty());
        f.run_at(
            "PreCompact",
            json!({"session_id": s, "trigger": "manual", "custom_instructions": null}),
            T0 + 5000,
        );
        let out = f.run_at("Stop", json!({"session_id": s, "stop_hook_active": false, "last_assistant_message": "끝났습니다."}), T0 + 6000);
        assert!(
            out.stdout.is_none(),
            "default mode: edits and a test run without a narrative, and still no request; \
             the narrative is written when the owner asks"
        );
        let out = f.run_at(
            "SessionEnd",
            json!({"session_id": s, "reason": "prompt_input_exit"}),
            T0 + 7000,
        );
        assert!(out.stdout.is_none(), "SessionEnd prints nothing");

        let events = f.events(s);
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec![
                "session_start",
                "prompt",
                "file_edit",
                "bash",
                "bash_failed",
                "compact",
                "stop",
                "session_end"
            ]
        );
        assert_eq!(events[0].payload["source"], "startup");
        assert_eq!(events[0].payload["project"], "proj");
        assert_eq!(
            events[0].payload["git_root_name"],
            Value::Null,
            "the fixture is not a git repository"
        );
        assert_eq!(
            events[2].payload,
            json!({"tool": "Edit", "path": "src/auth.rs", "agent": false})
        );
        assert_eq!(events[3].payload["test"]["status"], "passed");
        assert_eq!(events[4].payload["exit_code"], 101);
        assert_eq!(events[5].payload, json!({}));
        assert_eq!(events[6].payload["last_assistant_message"], "끝났습니다.");
        assert_eq!(events[7].payload["reason"], "prompt_input_exit");
        assert_eq!(
            events[1].ts,
            workspace_core::time::fmt_ts(T0 + 1000),
            "the hook stamps its own clock"
        );
        assert!(
            events.iter().all(|e| e.id.len() == 26),
            "every event has a ULID"
        );
        // Flush is started for SessionStart (all), Stop and SessionEnd (this session).
        assert_eq!(
            f.flushes.borrow().as_slice(),
            &[
                FlushTarget::All,
                FlushTarget::Session(s.into()),
                FlushTarget::Session(s.into())
            ]
        );
        let meta = Outbox::new(&f.dirs).read_meta(s).unwrap();
        assert_eq!(meta.project, "proj");
    }

    #[test]
    fn no_flush_is_started_without_login() {
        let f = Fixture::new("hook-nologin");
        f.run_at(
            "SessionStart",
            json!({"session_id": "s", "source": "startup"}),
            T0,
        );
        f.run_at("Stop", json!({"session_id": "s"}), T0 + 1);
        assert!(f.flushes.borrow().is_empty());
        assert_eq!(f.events("s").len(), 2, "events are still recorded locally");
    }

    #[test]
    fn narrative_request_is_throttled_and_honours_stop_hook_active() {
        let f = Fixture::new("hook-narrative");
        f.set_mode("auto");
        let s = "sess-n";
        let edit = |f: &Fixture, t: i64| {
            f.run_at(
                "PostToolUse",
                json!({"session_id": s, "tool_name": "Write", "tool_input": {"file_path": f.root.join("a.rs").to_string_lossy()}}),
                t,
            )
        };
        f.run_at(
            "SessionStart",
            json!({"session_id": s, "source": "startup"}),
            T0,
        );
        // A stop without any work: nothing to describe.
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + MIN)
                .stdout
                .is_none()
        );

        edit(&f, T0 + 2 * MIN);
        // Claude is already continuing because of a stop hook: stay quiet.
        assert!(
            f.run_at(
                "Stop",
                json!({"session_id": s, "stop_hook_active": true}),
                T0 + 3 * MIN
            )
            .stdout
            .is_none()
        );
        // First real stop with work: ask once.
        let out = f
            .run_at(
                "Stop",
                json!({"session_id": s, "stop_hook_active": false}),
                T0 + 4 * MIN,
            )
            .stdout
            .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "Stop");
        assert!(
            v["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .contains(s)
        );
        // Claude ignored it; the next stops within 30 minutes do not nag.
        edit(&f, T0 + 5 * MIN);
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + 6 * MIN)
                .stdout
                .is_none()
        );
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + 33 * MIN)
                .stdout
                .is_none()
        );
        // 30 minutes after the request: ask again.
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + 35 * MIN)
                .stdout
                .is_some()
        );

        // A narrative arrives (as the MCP tool would append it).
        let ob = Outbox::new(&f.dirs);
        ob.append(
            s,
            &[SessionEvent::new(
                event_kind::NARRATIVE,
                T0 + 36 * MIN,
                json!({"summary": "요약"}),
            )],
        )
        .unwrap();
        // No new work after it: quiet, however much time passes.
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + 120 * MIN)
                .stdout
                .is_none()
        );
        // New work right after the narrative: wait for the interval, then ask for an update.
        edit(&f, T0 + 121 * MIN);
        ob.append(
            s,
            &[SessionEvent::new(
                event_kind::NARRATIVE,
                T0 + 122 * MIN,
                json!({"summary": "요약 2"}),
            )],
        )
        .unwrap();
        edit(&f, T0 + 123 * MIN);
        assert!(
            f.run_at("Stop", json!({"session_id": s}), T0 + 124 * MIN)
                .stdout
                .is_none()
        );
        let out = f
            .run_at("Stop", json!({"session_id": s}), T0 + 160 * MIN)
            .stdout
            .unwrap();
        assert!(out.contains("마지막 서술 기록 이후"));
        assert_eq!(ob.read_narrative_state(s).requests, 3);
    }

    #[test]
    fn narrative_modes() {
        let f = Fixture::new("hook-modes");
        let edit_and_stop = |f: &Fixture, s: &str| {
            f.run_at(
                "PostToolUse",
                json!({"session_id": s, "tool_name": "Write", "tool_input": {"file_path": "x.rs"}}),
                T0,
            );
            f.run_at("Stop", json!({"session_id": s}), T0 + MIN).stdout
        };
        let set = |mode: &str, mechanism: &str| {
            let mut cfg = Config::default();
            cfg.narrative.mode = mode.into();
            cfg.narrative.mechanism = mechanism.into();
            cfg.save(&f.dirs).unwrap();
        };
        // No config file at all: the default mode, nothing on Stop.
        assert!(edit_and_stop(&f, "default").is_none());
        assert_eq!(
            Outbox::new(&f.dirs)
                .read_narrative_state("default")
                .requests,
            0
        );
        set("manual", "context");
        assert!(edit_and_stop(&f, "manual").is_none());
        // The former name of that mode, and text that is no mode at all.
        set("off", "context");
        assert!(edit_and_stop(&f, "off").is_none());
        set("sometimes", "block");
        assert!(edit_and_stop(&f, "unknown").is_none());
        set("nudge", "context");
        let v: Value = serde_json::from_str(&edit_and_stop(&f, "nudge").unwrap()).unwrap();
        assert!(
            v["systemMessage"]
                .as_str()
                .unwrap()
                .contains("/worktrail-journal:wrap")
        );
        set("auto", "block");
        let v: Value = serde_json::from_str(&edit_and_stop(&f, "block").unwrap()).unwrap();
        assert_eq!(v["decision"], "block");
    }

    #[test]
    fn session_start_adds_the_journal_hint_only_in_enabled_projects() {
        let f = Fixture::new("hook-hint");
        let hint = |out: &HookOutcome| -> Option<String> {
            let v: Value = serde_json::from_str(out.stdout.as_deref()?).unwrap();
            assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
            assert_eq!(v.as_object().unwrap().len(), 1, "nothing but the context");
            Some(
                v["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        };
        // Every kind of start gets it: after a compaction the earlier one is gone.
        for (i, source) in ["startup", "resume", "clear", "compact"].iter().enumerate() {
            let out = f.run_at(
                "SessionStart",
                json!({"session_id": "sess-h", "source": source}),
                T0 + i as i64 * MIN,
            );
            let text = hint(&out).unwrap();
            assert!(text.contains("\"sess-h\""), "{source}");
            assert!(text.contains(&crate::full_tool_name()));
            assert!(text.contains("진행 내용 정리해서 적어줘"));
            assert!(text.contains("요청할 때만"));
        }
        // A project that is not enabled: no output, nothing recorded.
        let out = f.run_at(
            "SessionStart",
            json!({"session_id": "other", "source": "startup", "cwd": "/somewhere/else"}),
            T0,
        );
        assert!(out.stdout.is_none() && out.recorded.is_empty());
        // A paused session is left alone as well.
        outbox::set_paused(&f.dirs, "quiet", true).unwrap();
        let out = f.run_at(
            "SessionStart",
            json!({"session_id": "quiet", "source": "startup"}),
            T0,
        );
        assert!(out.stdout.is_none());
        // Auto mode says that the Stop hook asks too.
        f.set_mode("auto");
        let out = f.run_at(
            "SessionStart",
            json!({"session_id": "sess-a", "source": "startup"}),
            T0,
        );
        assert!(hint(&out).unwrap().contains("Stop 훅이 요청할 때"));
        // The hint can be switched off.
        let (mut cfg, _) = Config::load(&f.dirs);
        cfg.narrative.session_hint = false;
        cfg.save(&f.dirs).unwrap();
        let out = f.run_at(
            "SessionStart",
            json!({"session_id": "sess-b", "source": "startup"}),
            T0,
        );
        assert_eq!(out.recorded, vec!["session_start"]);
        assert!(out.stdout.is_none());
    }

    #[test]
    fn paused_sessions_and_bad_input_are_ignored() {
        let f = Fixture::new("hook-paused");
        outbox::set_paused(&f.dirs, "p", true).unwrap();
        assert_eq!(
            f.run_at(
                "UserPromptSubmit",
                json!({"session_id": "p", "prompt": "x"}),
                T0
            )
            .skipped,
            Some("session paused")
        );
        assert!(f.events("p").is_empty());
        outbox::set_paused(&f.dirs, "p", false).unwrap();
        assert_eq!(
            f.run_at(
                "UserPromptSubmit",
                json!({"session_id": "p", "prompt": "x"}),
                T0
            )
            .recorded
            .len(),
            2
        );

        let spawn = |_t: FlushTarget| {};
        let env = HookEnv {
            dirs: &f.dirs,
            project_dir: Some(f.root.clone()),
            env_session_id: None,
            now_ms: T0,
            spawn_flush: &spawn,
        };
        // Not JSON, empty input, unknown event, missing session id: no panic, nothing recorded.
        assert_eq!(
            run(&env, Some("Stop"), b"not json at all").skipped,
            Some("no session id")
        );
        assert_eq!(run(&env, Some("Stop"), b"").skipped, Some("no session id"));
        assert_eq!(
            run(&env, Some("Whatever"), b"{}").skipped,
            Some("unknown event")
        );
        assert_eq!(
            run(&env, None, b"{\"session_id\": \"x\"}").skipped,
            Some("unknown event")
        );
        assert_eq!(
            run(&env, Some("Stop"), br#"{"session_id": "a#b"}"#).skipped,
            Some("unusable session id")
        );
        // Wrong types everywhere: the event is still recorded with what could be read.
        let odd = json!({"session_id": "odd", "hook_event_name": "Stop", "stop_hook_active": "yes", "last_assistant_message": 5, "cwd": 7});
        let out = run(&env, None, odd.to_string().as_bytes());
        assert_eq!(out.recorded, vec!["session_start", "stop"]);
        assert!(
            std::fs::read_to_string(f.dirs.log_file())
                .unwrap()
                .contains("unreadable hook input")
        );
    }

    #[test]
    fn extra_redaction_patterns_from_config_are_applied() {
        let f = Fixture::new("hook-redact");
        let cfg = Config {
            redact_patterns: vec!["ACME-[0-9]{6}".into(), "(unclosed".into()],
            ..Default::default()
        };
        cfg.save(&f.dirs).unwrap();
        f.run_at("UserPromptSubmit", json!({"session_id": "r", "prompt": "고객 번호 ACME-123456 확인, 비밀번호는 password=hunter2hunter2"}), T0);
        let text = f.events("r")[1].payload["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            !text.contains("ACME-123456") && !text.contains("hunter2"),
            "{text}"
        );
        assert_eq!(text.matches("[REDACTED]").count(), 2);
        // The broken pattern is reported in the log, not fatal.
        assert!(
            std::fs::read_to_string(f.dirs.log_file())
                .unwrap()
                .contains("redact pattern skipped")
        );
        // What reached the disk is already redacted.
        let raw = std::fs::read_to_string(Outbox::new(&f.dirs).events_path("r").unwrap()).unwrap();
        assert!(!raw.contains("hunter2") && !raw.contains("ACME-123456"));
    }
}
