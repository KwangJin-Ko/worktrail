//! Command line of `kjko-workspace-hook`.
//!
//! The parser is written by hand: the binary is started for every hook event, and the
//! `hook` path must not pay for a general argument parser. User-facing text is Korean.

use crate::config::{self, Config, NarrativeMode, Projects};
use crate::flush;
use crate::hook_handler::{self, FlushTarget, HookEnv};
use crate::manual_note;
use crate::mcp::{self, McpEnv};
use crate::outbox::{self, Outbox};
use crate::paths::{self, Dirs};
use crate::render_today;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Largest hook input we read (a Write tool call carries the whole file content).
const MAX_STDIN_BYTES: u64 = 64 * 1024 * 1024;

const HELP: &str = "\
kjko-workspace-hook: Claude Code 작업을 kjko's workspace 업무일지로 보내는 수집 프로그램

사용법:
  kjko-workspace-hook enable [폴더]            이 프로젝트(git 루트, 없으면 폴더)를 기록 대상으로 추가
  kjko-workspace-hook disable [폴더]           기록 대상에서 제거
  kjko-workspace-hook status [--json]          설정, 현재 폴더의 기록 여부, 보관함 상태
  kjko-workspace-hook login --server 주소 --token 토큰 [--no-check]
                                     서버 주소와 토큰 저장 (토큰은 '-' 로 표준입력, 또는 KJKO_TOKEN)
  kjko-workspace-hook flush [--all | 세션ID]   아직 안 보낸 기록을 서버로 전송 (기본: 전부)
  kjko-workspace-hook render [--today | --date YYYY-MM-DD]
                                     로컬 보관함의 그날 세션을 마크다운으로 출력 (서버 없이 동작)
  kjko-workspace-hook narrative [manual|auto|nudge]
                                     서술(요약, 한 일, 선택과 이유...) 작성 방식 보기/바꾸기
                                     manual(기본): 세션에서 \"진행 내용 정리해서 적어줘\" 처럼 요청할 때만 작성
                                     auto: 작업이 끝날 때 Stop 훅이 Claude에게 작성을 요청 (턴이 하나 더 생김)
                                     nudge: 작업이 끝날 때 한 줄 안내만 표시
  kjko-workspace-hook pause [--session ID]     이 세션 기록 중지 (resume 으로 다시 시작)
  kjko-workspace-hook resume [--session ID]
  kjko-workspace-hook note 내용...             오늘 일지에 직접 메모 추가

Claude Code가 부르는 명령:
  kjko-workspace-hook hook <이벤트>            훅 입력(JSON)을 표준입력으로 받아 보관함에 기록
  kjko-workspace-hook mcp                      stdio MCP 서버 (journal_note 도구)

환경 변수: KJKO_CONFIG_DIR, KJKO_STATE_DIR (설정/상태 폴더 위치 바꾸기)
";

const NO_DIRS: &str = "설정/상태 폴더 위치를 정할 수 없습니다 (홈 폴더를 알 수 없음). \
HOME 을 설정하거나 KJKO_CONFIG_DIR 와 KJKO_STATE_DIR 를 둘 다 지정하세요. \
현재 폴더에는 아무것도 쓰지 않습니다.";

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_string(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Entry point. Returns the process exit code.
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Started without arguments and with piped input: treat it as a hook call and take the
    // event name from the input. Never print help into a hook.
    let as_hook = args.is_empty() && !std::io::stdin().is_terminal();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or(&[]);
    match cmd {
        _ if as_hook => {}
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            return 0;
        }
        "version" | "--version" | "-V" => {
            println!("kjko-workspace-hook {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        _ => {}
    }
    let Some(dirs) = Dirs::from_env() else {
        // Nowhere safe to read or write. A hook stays silent and succeeds (it must never
        // disturb the session); a command the owner typed says what to do.
        if as_hook || cmd == "hook" {
            return 0;
        }
        eprintln!("{NO_DIRS}");
        return 1;
    };
    if as_hook {
        return cmd_hook(&dirs, &[]);
    }
    match cmd {
        "hook" => cmd_hook(&dirs, rest),
        "flush" => cmd_flush(&dirs, rest),
        "mcp" => cmd_mcp(&dirs),
        "enable" => cmd_enable(&dirs, rest, true),
        "disable" => cmd_enable(&dirs, rest, false),
        "status" => cmd_status(&dirs, rest),
        "login" => cmd_login(&dirs, rest),
        "render" => cmd_render(&dirs, rest),
        "narrative" => cmd_narrative(&dirs, rest),
        "pause" => cmd_pause(&dirs, rest, true),
        "resume" => cmd_pause(&dirs, rest, false),
        "note" => cmd_note(&dirs, rest),
        other => {
            eprintln!("알 수 없는 명령: {other}\n\n{HELP}");
            2
        }
    }
}

/// Value of `--name value` or `--name=value`.
fn opt_value(args: &[String], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix(&prefix) {
            return Some(v.to_string());
        }
    }
    None
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Arguments that are neither options nor values of the listed value-options.
fn positionals<'a>(args: &'a [String], value_opts: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if value_opts.contains(&a.as_str()) {
            it.next();
        } else if !a.starts_with("--") || a == "-" {
            out.push(a.as_str());
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// hook
// ---------------------------------------------------------------------------------------

fn spawn_flush(dirs: &Dirs, target: FlushTarget) {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            crate::log::log(dirs, "hook", &format!("current_exe failed: {e}"));
            return;
        }
    };
    let args: Vec<&OsStr> = match &target {
        FlushTarget::All => vec![
            OsStr::new("flush"),
            OsStr::new("--all"),
            OsStr::new("--quiet"),
        ],
        FlushTarget::Session(id) => vec![
            OsStr::new("flush"),
            OsStr::new("--quiet"),
            OsStr::new("--session"),
            OsStr::new(id),
        ],
    };
    if let Err(e) = crate::detached_process::spawn_detached(&exe, &args) {
        crate::log::log(dirs, "hook", &format!("could not start the flush: {e}"));
    }
}

fn cmd_hook(dirs: &Dirs, rest: &[String]) -> i32 {
    // A panic must not turn into a failed hook: log it and exit 0.
    let result = std::panic::catch_unwind(|| {
        let stdin = std::io::stdin();
        // Nothing is enabled on this machine: do not keep or parse the input, which for a
        // Write or Edit call carries the whole file. It is still read to the end, so that
        // Claude Code never writes into a closed pipe.
        if Projects::load(dirs).0.projects.is_empty() {
            if !stdin.is_terminal() {
                let _ = std::io::copy(
                    &mut stdin.lock().take(MAX_STDIN_BYTES),
                    &mut std::io::sink(),
                );
            }
            if has_flag(rest, "--debug") {
                eprintln!("recorded=[] skipped=Some(\"no project enabled\")");
            }
            return;
        }
        let mut input = Vec::new();
        if !stdin.is_terminal() {
            let _ = stdin.lock().take(MAX_STDIN_BYTES).read_to_end(&mut input);
        }
        let spawn = |target: FlushTarget| spawn_flush(dirs, target);
        let env = HookEnv {
            dirs,
            project_dir: env_path("CLAUDE_PROJECT_DIR"),
            env_session_id: env_string("CLAUDE_CODE_SESSION_ID"),
            now_ms: workspace_core::time::now_ms(),
            spawn_flush: &spawn,
        };
        let event_arg = rest
            .iter()
            .find(|a| !a.starts_with("--"))
            .map(String::as_str);
        let outcome = hook_handler::run(&env, event_arg, &input);
        if let Some(out) = &outcome.stdout {
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(out.as_bytes());
            let _ = stdout.write_all(b"\n");
            let _ = stdout.flush();
        }
        if has_flag(rest, "--debug") {
            eprintln!(
                "recorded={:?} skipped={:?}",
                outcome.recorded, outcome.skipped
            );
        }
    });
    if result.is_err() {
        crate::log::log(dirs, "hook", "panic in hook handler");
    }
    0
}

// ---------------------------------------------------------------------------------------
// flush
// ---------------------------------------------------------------------------------------

fn cmd_flush(dirs: &Dirs, rest: &[String]) -> i32 {
    let quiet = has_flag(rest, "--quiet");
    let (cfg, err) = Config::load(dirs);
    if let Some(e) = err {
        crate::log::log(dirs, "flush", &e);
        if !quiet {
            eprintln!("설정 파일을 읽지 못했습니다: {e}");
        }
    }
    let session = opt_value(rest, "--session").or_else(|| {
        positionals(rest, &["--session"])
            .first()
            .map(|s| s.to_string())
    });
    if let Some(id) = session.filter(|_| !has_flag(rest, "--all")) {
        return match flush::flush_session_logged(dirs, &cfg, &id) {
            Ok(r) => {
                if !quiet {
                    println!(
                        "세션 {id}: 전송 {}건 (새로 저장 {}, 중복 {})",
                        r.sent, r.accepted, r.duplicates
                    );
                }
                0
            }
            Err(e) => {
                if !quiet {
                    eprintln!(
                        "전송 실패: {e}\n기록은 로컬 보관함에 그대로 있으며 다음 전송 때 다시 보냅니다."
                    );
                }
                1
            }
        };
    }
    let report = flush::flush_all(dirs, &cfg);
    // Queued notes go out only when the server took the session events (or there were none):
    // a server that is down or is not ours must not be asked again for every note.
    let (notes_sent, notes_left) = if cfg.endpoint().is_some() && report.errors.is_empty() {
        manual_note::send_pending(dirs, &cfg)
    } else {
        (0, manual_note::pending_count(dirs))
    };
    if !quiet {
        if report.sessions_with_pending == 0 && report.errors.is_empty() {
            println!("보낼 기록이 없습니다.");
        } else {
            println!(
                "세션 {}개 중 {}개 전송: 이벤트 {}건 (새로 저장 {}, 중복 {})",
                report.sessions_with_pending,
                report.sessions_flushed,
                report.sent,
                report.accepted,
                report.duplicates
            );
        }
        if notes_sent > 0 || notes_left > 0 {
            println!("메모: 전송 {notes_sent}건, 대기 {notes_left}건");
        }
        if report.sessions_busy > 0 {
            println!(
                "세션 {}개는 다른 전송이 처리하는 중이라 건너뛰었습니다.",
                report.sessions_busy
            );
        }
        if report.pruned > 0 {
            println!("오래된 세션 파일 {}개를 정리했습니다.", report.pruned);
        }
        for e in &report.errors {
            eprintln!("전송 실패: {e}");
        }
        if !report.errors.is_empty() {
            eprintln!("기록은 로컬 보관함에 그대로 있으며 다음 전송 때 다시 보냅니다.");
        }
    }
    if report.errors.is_empty() { 0 } else { 1 }
}

// ---------------------------------------------------------------------------------------
// mcp
// ---------------------------------------------------------------------------------------

fn cmd_mcp(dirs: &Dirs) -> i32 {
    let now = workspace_core::time::now_ms;
    let env = McpEnv {
        dirs,
        project_dir: env_path("CLAUDE_PROJECT_DIR").or_else(|| std::env::current_dir().ok()),
        env_session_id: env_string("CLAUDE_CODE_SESSION_ID"),
        now_ms: &now,
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    match mcp::serve(&env, stdin.lock(), stdout.lock()) {
        Ok(()) => 0,
        Err(e) => {
            crate::log::log(dirs, "mcp", &format!("server stopped: {e}"));
            1
        }
    }
}

// ---------------------------------------------------------------------------------------
// enable / disable / status
// ---------------------------------------------------------------------------------------

fn target_dir(rest: &[String]) -> Result<PathBuf, String> {
    match positionals(rest, &[]).first() {
        Some(p) => {
            let p = PathBuf::from(p);
            if p.is_dir() {
                Ok(p)
            } else {
                Err(format!("폴더가 아닙니다: {}", p.display()))
            }
        }
        None => std::env::current_dir().map_err(|e| format!("현재 폴더를 알 수 없습니다: {e}")),
    }
}

fn cmd_enable(dirs: &Dirs, rest: &[String], enable: bool) -> i32 {
    let dir = match target_dir(rest) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let (mut projects, err) = Projects::load(dirs);
    if let Some(e) = err {
        eprintln!("허용 목록 파일을 읽지 못했습니다: {e}");
        return 1;
    }
    let root = if enable {
        config::project_root_for(&dir)
    } else {
        // Disable the enabled root this folder belongs to (it may be a parent).
        let canon = paths::canonical(&dir);
        projects
            .find(&canon)
            .map(|p| PathBuf::from(&p.root))
            .unwrap_or_else(|| config::project_root_for(&dir))
    };
    let changed = if enable {
        projects.enable(
            &root,
            &workspace_core::time::fmt_ts(workspace_core::time::now_ms()),
        )
    } else {
        projects.disable(&root)
    };
    if changed && let Err(e) = projects.save(dirs) {
        eprintln!("허용 목록을 저장하지 못했습니다: {e}");
        return 1;
    }
    let shown = root.display();
    match (enable, changed) {
        (true, true) => {
            let kind = if root.join(".git").exists() {
                "git 저장소"
            } else {
                "폴더"
            };
            println!("기록을 켰습니다: {shown} ({kind})");
            println!("이 폴더와 하위 폴더에서 시작한 Claude Code 세션이 업무일지에 기록됩니다.");
            let (cfg, _) = Config::load(dirs);
            if cfg.endpoint().is_none() {
                println!(
                    "아직 서버가 설정되지 않았습니다. 기록은 로컬 보관함에 쌓이며, `kjko-workspace-hook login --server 주소 --token 토큰` 뒤에 전송됩니다."
                );
            }
        }
        (true, false) => println!("이미 기록 중입니다: {shown}"),
        (false, true) => println!("기록을 껐습니다: {shown}"),
        (false, false) => println!("기록 대상이 아닙니다: {shown}"),
    }
    0
}

fn human_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn mask_token(token: &str) -> String {
    let head: String = token.chars().take(9).collect();
    format!("{head}… ({}자)", token.chars().count())
}

fn cmd_status(dirs: &Dirs, rest: &[String]) -> i32 {
    let (cfg, cfg_err) = Config::load(dirs);
    let (projects, proj_err) = Projects::load(dirs);
    let cwd = std::env::current_dir().ok();
    let here = cwd.as_deref().and_then(|c| projects.find_resolving(c));
    let sessions = Outbox::new(dirs).sessions();
    let pending: Vec<_> = sessions.iter().filter(|s| s.pending_bytes() > 0).collect();
    let pending_bytes: u64 = pending.iter().map(|s| s.pending_bytes()).sum();
    let st = flush::FlushStatus::load(dirs);
    let pending_notes = manual_note::pending_count(dirs);

    if has_flag(rest, "--json") {
        let v = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "config_dir": dirs.config, "state_dir": dirs.state,
            "server": cfg.server, "token_set": cfg.token.as_deref().is_some_and(|t| !t.is_empty()),
            "narrative": {"mode": cfg.narrative_mode().as_str(), "interval_minutes": cfg.narrative.interval_minutes, "mechanism": cfg.narrative.mechanism, "session_hint": cfg.narrative.session_hint},
            "cwd": cwd, "cwd_enabled": here.is_some(), "cwd_project": here.map(|p| p.name.clone()),
            "projects": projects.projects,
            "sessions": sessions.len(), "pending_sessions": pending.len(), "pending_bytes": pending_bytes, "pending_notes": pending_notes,
            "last_flush": {"ok_at": st.last_ok_at, "error_at": st.last_error_at, "error": st.last_error},
            "https": cfg!(feature = "https"),
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }

    println!("kjko-workspace-hook {}", env!("CARGO_PKG_VERSION"));
    println!("설정 폴더: {}", dirs.config.display());
    println!("상태 폴더: {}", dirs.state.display());
    for e in [cfg_err, proj_err].into_iter().flatten() {
        println!("경고: {e}");
    }
    match (&cfg.server, &cfg.token) {
        (Some(s), Some(t)) if !s.is_empty() && !t.is_empty() => {
            println!("서버: {s} (토큰 {})", mask_token(t))
        }
        _ => println!("서버: 설정되지 않음 (kjko-workspace-hook login --server 주소 --token 토큰)"),
    }
    println!(
        "서술 방식: {}",
        match cfg.narrative_mode() {
            NarrativeMode::Manual =>
                "manual (세션에서 \"진행 내용 정리해서 적어줘\" 처럼 요청할 때 작성)".to_string(),
            mode => format!(
                "{} ({}분 간격{})",
                mode.as_str(),
                cfg.narrative.interval_minutes,
                if cfg.narrative.mechanism.eq_ignore_ascii_case("block") {
                    ", block 방식"
                } else {
                    ""
                }
            ),
        }
    );
    if !cfg.narrative.session_hint {
        println!("세션 시작 안내: 꺼짐 (narrative.session_hint=false)");
    }
    match (&cwd, here) {
        (Some(c), Some(p)) => println!("현재 폴더: {} → 기록함 (프로젝트 {})", c.display(), p.name),
        (Some(c), None) => println!(
            "현재 폴더: {} → 기록하지 않음 (kjko-workspace-hook enable 로 켭니다)",
            c.display()
        ),
        (None, _) => {}
    }
    println!("기록하는 프로젝트 {}개", projects.projects.len());
    for p in &projects.projects {
        println!("  - {}", p.root);
    }
    println!(
        "보관함: 세션 {}개, 아직 안 보낸 세션 {}개 ({})",
        sessions.len(),
        pending.len(),
        human_bytes(pending_bytes)
    );
    if pending_notes > 0 {
        println!("대기 중인 메모: {pending_notes}건");
    }
    if let Some(t) = &st.last_ok_at {
        println!("마지막 전송 성공: {t}");
    }
    if let (Some(t), Some(e)) = (&st.last_error_at, &st.last_error) {
        println!("마지막 전송 오류: {t} {e}");
    }
    0
}

// ---------------------------------------------------------------------------------------
// login
// ---------------------------------------------------------------------------------------

fn cmd_login(dirs: &Dirs, rest: &[String]) -> i32 {
    let Some(server_arg) = opt_value(rest, "--server") else {
        eprintln!(
            "--server 주소가 필요합니다. 예: kjko-workspace-hook login --server http://10.0.0.5:8787 --token kjko_..."
        );
        return 2;
    };
    let server = match config::normalize_server(&server_arg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let token = match opt_value(rest, "--token").as_deref() {
        Some("-") => {
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            line.trim().to_string()
        }
        Some(t) => t.trim().to_string(),
        None => env_string("KJKO_TOKEN").unwrap_or_default(),
    };
    if token.is_empty() {
        eprintln!(
            "--token 토큰이 필요합니다 (서버에서 `kjko-workspace token new --name 이름` 으로 만듭니다)."
        );
        return 2;
    }
    let (mut cfg, _) = Config::load(dirs);
    cfg.server = Some(server.clone());
    cfg.token = Some(token.clone());

    let mut note = String::new();
    if !has_flag(rest, "--no-check") {
        match crate::http::get(
            &format!("{server}/api/v1/me"),
            &token,
            Duration::from_secs(8),
        ) {
            Ok(resp) if resp.status == 200 => {
                // A 200 alone proves nothing (captive portal, another service on the port):
                // it has to be the answer of `GET /api/v1/me`.
                let me: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
                if !me.get("username").is_some_and(Value::is_string) {
                    eprintln!(
                        "그 주소는 200으로 답했지만 kjko's workspace 서버의 응답이 아닙니다. 서버 주소(포트 포함)를 확인하세요. 설정을 저장하지 않았습니다."
                    );
                    return 1;
                }
                if let Some(tz) = me.get("tz").and_then(Value::as_str) {
                    cfg.tz = tz.to_string();
                }
                if let Some(h) = me.get("day_boundary_hour").and_then(Value::as_i64) {
                    cfg.day_boundary_hour = h.clamp(0, 23) as i8;
                }
                note = format!(
                    "서버 확인 완료 (계정 {}).",
                    me.get("username").and_then(Value::as_str).unwrap_or("?")
                );
            }
            Ok(resp) if resp.status == 401 => {
                eprintln!("서버가 토큰을 거부했습니다 (401). 설정을 저장하지 않았습니다.");
                return 1;
            }
            Ok(resp) => {
                eprintln!(
                    "서버가 예상과 다른 응답을 했습니다 ({}). kjko's workspace 서버 주소가 맞는지 확인하세요. 설정을 저장하지 않았습니다.",
                    resp.status
                );
                return 1;
            }
            Err(e) => {
                note = format!(
                    "서버에 연결하지 못해 확인은 건너뛰었습니다 ({e}). 기록은 로컬에 쌓이고 서버가 켜지면 전송됩니다."
                );
            }
        }
    }
    if let Err(e) = cfg.save(dirs) {
        eprintln!("설정을 저장하지 못했습니다: {e}");
        return 1;
    }
    println!(
        "저장했습니다: {} (본인만 읽을 수 있음)",
        dirs.config_file().display()
    );
    if !note.is_empty() {
        println!("{note}");
    }
    0
}

// ---------------------------------------------------------------------------------------
// render / narrative / pause / note
// ---------------------------------------------------------------------------------------

fn cmd_render(dirs: &Dirs, rest: &[String]) -> i32 {
    let (cfg, _) = Config::load(dirs);
    let date = match opt_value(rest, "--date") {
        Some(d) if workspace_core::time::parse_date(&d).is_some() => d,
        Some(d) => {
            eprintln!("날짜 형식이 잘못되었습니다 (YYYY-MM-DD): {d}");
            return 2;
        }
        None => render_today::today(&cfg, workspace_core::time::now_ms()),
    };
    print!("{}", render_today::render_day(dirs, &cfg, &date));
    0
}

fn cmd_narrative(dirs: &Dirs, rest: &[String]) -> i32 {
    let (mut cfg, _) = Config::load(dirs);
    let Some(arg) = positionals(rest, &[]).first().copied() else {
        println!("{}", cfg.narrative_mode().as_str());
        return 0;
    };
    let Some(mode) = NarrativeMode::parse(arg) else {
        eprintln!("manual, auto, nudge 중 하나를 고르세요.");
        return 2;
    };
    cfg.narrative.mode = mode.as_str().to_string();
    if let Err(e) = cfg.save(dirs) {
        eprintln!("설정을 저장하지 못했습니다: {e}");
        return 1;
    }
    println!(
        "{}",
        match mode {
            NarrativeMode::Manual =>
                "서술 방식: manual. 세션에서 \"진행 내용 정리해서 적어줘\", \"업무일지 작성해줘\" 처럼 요청하거나 /kjko-workspace-journal:wrap 을 실행할 때 일지 서술을 씁니다. 사실 기록(프롬프트, 파일, 명령, 테스트)은 항상 자동입니다.",
            NarrativeMode::Auto =>
                "서술 방식: auto. 작업이 끝날 때 Stop 훅이 Claude에게 일지 서술을 요청합니다 (턴이 하나 더 생깁니다). 직접 요청해도 씁니다.",
            NarrativeMode::Nudge =>
                "서술 방식: nudge. 작업이 끝날 때 한 줄 안내만 보여 주고, 서술은 요청할 때 씁니다.",
        }
    );
    0
}

fn cmd_pause(dirs: &Dirs, rest: &[String], pause: bool) -> i32 {
    let id = opt_value(rest, "--session")
        .or_else(|| {
            positionals(rest, &["--session"])
                .first()
                .map(|s| s.to_string())
        })
        .or_else(|| env_string("CLAUDE_CODE_SESSION_ID"));
    let Some(id) = id else {
        eprintln!(
            "세션 ID를 알 수 없습니다. Claude Code 안에서 실행하거나 --session ID 를 주세요."
        );
        return 2;
    };
    match outbox::set_paused(dirs, &id, pause) {
        Ok(()) => {
            if pause {
                println!(
                    "이 세션({id})의 기록을 중지했습니다. 이미 기록된 내용은 그대로 남습니다. `kjko-workspace-hook resume` 으로 다시 시작합니다."
                );
            } else {
                println!("이 세션({id})의 기록을 다시 시작했습니다.");
            }
            0
        }
        Err(e) => {
            eprintln!("처리하지 못했습니다: {e}");
            1
        }
    }
}

fn project_here(dirs: &Dirs) -> Option<String> {
    let (projects, _) = Projects::load(dirs);
    let dir: Option<PathBuf> =
        env_path("CLAUDE_PROJECT_DIR").or_else(|| std::env::current_dir().ok());
    dir.as_deref()
        .and_then(|d: &Path| projects.find_resolving(d))
        .map(|p| p.name.clone())
}

fn cmd_note(dirs: &Dirs, rest: &[String]) -> i32 {
    let mut text = positionals(rest, &[]).join(" ");
    if text.trim().is_empty() || text.trim() == "-" {
        text.clear();
        if !std::io::stdin().is_terminal() {
            let _ = std::io::stdin()
                .lock()
                .take(1024 * 1024)
                .read_to_string(&mut text);
        }
    }
    if text.trim().is_empty() {
        eprintln!(
            "메모 내용이 비어 있습니다. 예: kjko-workspace-hook note \"배포 전에 마이그레이션 확인\""
        );
        return 2;
    }
    let (cfg, _) = Config::load(dirs);
    let body = manual_note::note_body(
        &text,
        project_here(dirs).as_deref(),
        workspace_core::time::now_ms(),
    );
    match manual_note::add_note(dirs, &cfg, &body) {
        Ok(manual_note::NoteOutcome::Sent) => {
            println!("오늘 일지에 메모를 추가했습니다.");
            0
        }
        Ok(manual_note::NoteOutcome::Rejected(reason)) => {
            eprintln!(
                "서버가 메모를 받지 않았습니다 ({reason}). 내용은 {} 에 남겨 두었습니다.",
                manual_note::rejected_file(dirs).display()
            );
            1
        }
        Ok(manual_note::NoteOutcome::Queued(reason)) => {
            println!(
                "서버에 보내지 못해 로컬에 보관했습니다 ({reason}). 다음 전송 때 일지에 추가됩니다."
            );
            0
        }
        Err(e) => {
            eprintln!("메모를 저장하지 못했습니다: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn option_parsing() {
        let args = s(&["--server", "http://h:1", "--token=abc", "--no-check", "pos"]);
        assert_eq!(opt_value(&args, "--server").as_deref(), Some("http://h:1"));
        assert_eq!(opt_value(&args, "--token").as_deref(), Some("abc"));
        assert_eq!(opt_value(&args, "--missing"), None);
        assert!(has_flag(&args, "--no-check"));
        assert_eq!(positionals(&args, &["--server"]), vec!["pos"]);
        assert_eq!(
            positionals(&s(&["--quiet", "--session", "id-1"]), &["--session"]),
            Vec::<&str>::new()
        );
        assert_eq!(
            positionals(&s(&["sess", "--quiet"]), &["--session"]),
            vec!["sess"]
        );
    }

    #[test]
    fn small_formatters() {
        assert_eq!(human_bytes(10), "10 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert!(mask_token("kjko_0123456789abcdef").starts_with("kjko_0123…"));
        assert!(!mask_token("kjko_0123456789abcdef").contains("abcdef"));
    }
}
