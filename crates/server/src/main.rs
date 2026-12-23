//! `worktrail` command line: the server and its maintenance commands.

use clap::{Parser, Subcommand};
use std::process::ExitCode;
use workspace_server::config::Config;
use workspace_server::db::Db;
use workspace_server::router::{AppState, serve};
use workspace_server::{app_updates, auth, backup, capture_policy, demo_data, reindex};

#[derive(Parser)]
#[command(name = "worktrail", version, about = "개인용 노트·업무관리 + Claude Code 자동 업무일지 서버")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// HTTP 서버를 실행한다 (WORKTRAIL_BIND, 기본 0.0.0.0:8787)
    Serve,
    /// 로그인 계정의 비밀번호를 정한다 (WORKTRAIL_PASSWORD 환경 변수 또는 입력)
    SetPassword {
        /// 계정 이름 (생략하면 기존 이름, 처음이면 admin)
        #[arg(long)]
        username: Option<String>,
    },
    /// API 토큰 관리
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// 지금 백업을 하나 만든다 (서버를 끄지 않아도 된다. 날마다 하는 백업은 서버가 스스로 한다)
    Backup,
    /// 샘플 데이터(태그 "샘플")를 넣는다. 기존 샘플은 먼저 지운다
    SeedDemo,
    /// seed-demo 가 넣은 샘플만 지운다 (직접 만든 항목은 태그가 "샘플" 이어도 지우지 않는다)
    ClearDemo,
    /// 세션을 다시 접고 검색 색인을 다시 만든다
    Reindex,
    /// 저장된 세션 이벤트로 일지 칸을 다시 만든다 (제목 규칙 같은 변경을 기존 칸에 반영; 직접 고친 값은 그대로)
    Refold,
    /// 플러그인(curl 훅)이 보내는 작업 기록을 어떤 프로젝트에서 받을지 정한다
    Capture {
        #[command(subcommand)]
        command: CaptureCommand,
    },
    /// 윈도우 앱 배포: 서명 키 확인, 새 빌드 올리기
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
}

#[derive(Subcommand)]
enum AppCommand {
    /// 앱을 빌드할 때 넣을 공개 키를 보여 준다 (서명 키가 없으면 만든다)
    Key,
    /// 지금 올라가 있는 버전을 보여 준다
    Status,
    /// 빌드한 실행 파일을 새 버전으로 올린다 (서버를 다시 켤 필요 없음)
    Publish {
        /// worktrail-app.exe 경로
        file: std::path::PathBuf,
        /// 버전 (예: 0.2.0). 올라가 있는 것보다 높아야 앱이 받아 간다
        #[arg(long)]
        version: String,
        /// 바뀐 점 한 줄
        #[arg(long)]
        notes: Option<String>,
    },
}

#[derive(Subcommand)]
enum CaptureCommand {
    /// 정책과 프로젝트별 상태를 보여 준다
    List,
    /// 정책을 정한다: all (모두 기록, 끈 프로젝트만 제외) 또는 approved_only (켠 프로젝트만 기록)
    Policy {
        /// all 또는 approved_only
        policy: String,
    },
    /// 프로젝트의 기록을 켜거나 끈다
    Set {
        /// 프로젝트 이름 (프로젝트 폴더 이름)
        project: String,
        /// on 또는 off
        state: String,
    },
    /// 프로젝트에 대한 결정을 지운다 (다음 이벤트부터 정책대로 처리)
    Forget {
        /// 프로젝트 이름
        project: String,
    },
}

fn state_label(state: &str) -> &str {
    match state {
        "on" => "기록함",
        "off" => "끔",
        "pending" => "승인 대기",
        other => other,
    }
}

async fn run_capture(db: &Db, command: CaptureCommand) -> Result<(), String> {
    let err = |e: workspace_server::error::ApiError| match e {
        workspace_server::error::ApiError::Validation(m) => m,
        other => format!("{other:?}"),
    };
    match command {
        CaptureCommand::List => {}
        CaptureCommand::Policy { policy } => {
            capture_policy::set_policy(db, policy.trim()).await.map_err(err)?;
        }
        CaptureCommand::Set { project, state } => {
            let p = capture_policy::set_project(db, &project, state.trim()).await.map_err(err)?;
            println!("프로젝트 '{}': {}", p.name, state_label(&p.state));
            return Ok(());
        }
        CaptureCommand::Forget { project } => {
            if capture_policy::forget_project(db, &project).await.map_err(err)? {
                println!("프로젝트 '{}' 에 대한 결정을 지웠습니다.", project.trim());
            } else {
                println!("프로젝트 '{}' 은(는) 목록에 없습니다.", project.trim());
            }
            return Ok(());
        }
    }
    let o = capture_policy::overview(db).await.map_err(|e| e.to_string())?;
    let policy = match o.policy.as_str() {
        capture_policy::POLICY_APPROVED_ONLY => "approved_only (켠 프로젝트만 기록, 처음 보는 프로젝트는 승인 대기)",
        _ => "all (모든 프로젝트 기록, 끈 프로젝트만 제외)",
    };
    println!("정책: {policy}");
    if o.projects.is_empty() {
        println!("아직 본 프로젝트가 없습니다.");
    }
    for p in o.projects {
        println!(
            "{:<10} {}  (세션 {}개, 마지막 기록 {})",
            state_label(&p.state),
            p.name,
            p.sessions,
            p.last_event_at.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

#[derive(Subcommand)]
enum TokenCommand {
    /// 새 토큰을 만들어 한 번만 출력한다
    New {
        /// 토큰 이름 (예: work-pc-hook)
        #[arg(long)]
        name: String,
    },
    /// 토큰 목록을 보여 준다 (번호, 이름, 만든 때, 마지막으로 쓴 때; 값은 보여 주지 않는다)
    List,
    /// 토큰을 지운다. 그 토큰을 쓰던 곳은 더는 접속하지 못한다
    Remove {
        /// `token list` 가 보여 주는 번호
        #[arg(long)]
        id: i64,
    },
}

fn read_password() -> Result<String, String> {
    if let Ok(pw) = std::env::var("WORKTRAIL_PASSWORD")
        && !pw.is_empty()
    {
        return Ok(pw);
    }
    let first = rpassword::prompt_password("새 비밀번호: ").map_err(|e| e.to_string())?;
    let second = rpassword::prompt_password("한 번 더: ").map_err(|e| e.to_string())?;
    if first != second {
        return Err("두 입력이 서로 다릅니다.".to_string());
    }
    Ok(first)
}

async fn run(cli: Cli) -> Result<(), String> {
    let cfg = Config::from_env();
    let db = Db::open(&cfg.db_path())
        .await
        .map_err(|e| format!("데이터베이스를 열 수 없습니다 ({}): {e}", cfg.db_path().display()))?;
    match cli.command {
        Command::Serve => {
            if auth::current_username(&db).await.is_none() {
                eprintln!("worktrail: 아직 계정이 없습니다. `worktrail set-password` 로 비밀번호를 먼저 정하세요.");
            }
            let state = AppState::new(cfg, db);
            serve(state).await.map_err(|e| format!("서버 오류: {e}"))?;
            return Ok(());
        }
        Command::SetPassword { username } => {
            let username = match username {
                Some(u) if !u.trim().is_empty() => u.trim().to_string(),
                _ => auth::current_username(&db).await.unwrap_or_else(|| "admin".to_string()),
            };
            let password = read_password()?;
            if password.chars().count() < 8 {
                return Err("비밀번호는 8자 이상이어야 합니다.".to_string());
            }
            auth::set_password(&db, &username, &password).await?;
            println!("계정 '{username}' 의 비밀번호를 저장했습니다. 기존 로그인 세션은 모두 해제되었습니다.");
        }
        Command::Token {
            command: TokenCommand::New { name },
        } => {
            let token = auth::create_token(&db, name.trim()).await.map_err(|e| e.to_string())?;
            eprintln!("토큰 '{}' 을(를) 만들었습니다. 다시 볼 수 없으니 지금 복사해 두세요:", name.trim());
            println!("{token}");
        }
        Command::Token {
            command: TokenCommand::List,
        } => {
            let tokens = auth::list_tokens(&db).await.map_err(|e| e.to_string())?;
            if tokens.is_empty() {
                println!("토큰이 없습니다. 만들려면: worktrail token new --name <이름>");
            }
            for (id, name, created, used) in tokens {
                println!("{id:>3}  {name}  (만든 때 {created}, 마지막 사용 {})", used.as_deref().unwrap_or("없음"));
            }
        }
        Command::Token {
            command: TokenCommand::Remove { id },
        } => match auth::remove_token(&db, id).await.map_err(|e| e.to_string())? {
            Some(name) => println!("토큰 {id} ('{name}') 을(를) 지웠습니다."),
            None => return Err(format!("번호 {id} 인 토큰이 없습니다. 번호는 worktrail token list 로 봅니다.")),
        },
        Command::Backup => {
            let now = jiff::Timestamp::now().to_zoned_datetime(cfg.tz.clone()).datetime();
            let made = backup::write(&db, &cfg, &format!("manual-{}", now.strftime("%Y-%m-%d-%H%M%S"))).await?;
            println!("백업했습니다: {}", made.display());
        }
        Command::SeedDemo => {
            let report = demo_data::seed_demo(&db, &cfg).await.map_err(|e| format!("{e:?}"))?;
            println!(
                "샘플 데이터를 넣었습니다 (기준일 {}): 문서 {}개, 태스크 {}개, 시간 블록 {}개, 세션 {}개 → 일지 칸 {}개, 이벤트 {}개.\n모든 샘플에는 태그 '샘플'이 붙어 있습니다. 지우려면: worktrail clear-demo",
                report.today, report.pages, report.tasks, report.blocks, report.sessions, report.entries, report.events
            );
        }
        Command::ClearDemo => {
            let r = demo_data::clear_demo(&db).await.map_err(|e| format!("{e:?}"))?;
            println!("샘플 항목 {}개와 샘플 세션 이벤트를 지웠습니다.", r.removed);
            if r.moved_to_trash > 0 {
                println!(
                    "샘플을 넣은 뒤 직접 고친 샘플 항목 {}개는 지우지 않고 휴지통으로 옮겼습니다.",
                    r.moved_to_trash
                );
            }
        }
        Command::Capture { command } => run_capture(&db, command).await?,
        Command::App { command } => match command {
            AppCommand::Key => println!("{}", app_updates::public_key_text(&cfg)?),
            AppCommand::Status => match app_updates::latest(&cfg) {
                Some(r) => println!("{} ({}, {} bytes, {})", r.version, r.file, r.size, r.published_at.unwrap_or_default()),
                None => println!("올라가 있는 앱이 없습니다."),
            },
            AppCommand::Publish { file, version, notes } => {
                let r = app_updates::publish(&cfg, &file, &version, notes, jiff::Timestamp::now().to_string())?;
                println!("앱 {} 을 올렸습니다: {} ({} bytes)", r.version, app_updates::app_dir(&cfg).join(&r.file).display(), r.size);
            }
        },
        Command::Refold => {
            let r = reindex::refold(&db, &cfg).await.map_err(|e| format!("{e:?}"))?;
            println!(
                "세션 {}개를 다시 접었습니다. 일지 칸 {}개 중 {}개가 바뀌었고, 그중 제목이 바뀐 칸은 {}개입니다.",
                r.sessions, r.entries, r.changed, r.retitled
            );
            if r.kept_titles > 0 {
                println!("직접 고친 제목 {}개는 그대로 두었습니다.", r.kept_titles);
            }
        }
        Command::Reindex => {
            let r = reindex::reindex(&db, &cfg).await.map_err(|e| format!("{e:?}"))?;
            println!(
                "세션 {}개를 다시 접고, 항목 {}개 중 {}개의 파생 값을 고치고, 검색 색인을 다시 만들었습니다.",
                r.sessions, r.items, r.refreshed
            );
            if r.redacted > 0 {
                println!(
                    "저장된 세션 이벤트와 자동 수정 이력 {}건에서 비밀 값을 새로 가렸습니다.",
                    r.redacted
                );
            }
        }
    }
    db.close().await;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("worktrail: {e}");
            ExitCode::FAILURE
        }
    }
}
