//! `kjko-workspace seed-demo` / `kjko-workspace clear-demo`: clearly marked Korean sample data.
//!
//! Every row created here is stamped in the internal column `item.demo_at` (migration 0004),
//! which nothing else can set; `clear-demo` goes by that stamp only. The tag `샘플` is there
//! for the owner to see and filter by, and is an ordinary tag: an item of the owner's that
//! carries it is never touched. Session entries are not written directly: synthetic hook
//! events go through the real ingest and fold, so the sample journal shows exactly what the
//! pipeline produces. All dates are relative to today's journal date at run time.

use crate::config::Config;
use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::ingest::ingest_tx;
use crate::items::{self, create_item_tx, patch_item_tx};
use crate::links_tags::put_link_tx;
use serde_json::{Map, Value, json};
use sqlx::SqliteConnection;
use std::collections::HashMap;
use workspace_core::time::{add_days, day_bounds, fmt_ts, local_time_ms, now_ms};
use workspace_core::{IngestRequest, Rel, SessionEvent, event_kind as k};

/// Tag on every sample item (for the owner's eyes; not what `clear-demo` goes by).
pub const DEMO_TAG: &str = "샘플";
/// Prefix of sample session ids.
pub const DEMO_SESSION_PREFIX: &str = "workspace-demo-";

pub struct SeedReport {
    pub today: String,
    pub pages: usize,
    pub tasks: usize,
    pub blocks: usize,
    pub sessions: usize,
    pub entries: usize,
    pub events: usize,
}

// ---------------------------------------------------------------------------------------
// clear-demo
// ---------------------------------------------------------------------------------------

pub struct ClearReport {
    /// Sample rows erased.
    pub removed: u64,
    /// Sample rows the owner edited after seeding: moved to the trash instead.
    pub moved_to_trash: u64,
}

/// Remove exactly the sample data: rows stamped by `seed-demo`, the stored events of the
/// sample sessions, and tags that no item uses any more as a result. A sample row the owner
/// edited after seeding is not erased but moved to the trash (and is an ordinary item from
/// then on), so nothing the owner wrote disappears for good.
pub async fn clear_demo(db: &Db) -> ApiResult<ClearReport> {
    let mut tx = db.begin().await?;
    let report = clear_demo_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(report)
}

async fn clear_demo_tx(conn: &mut SqliteConnection) -> ApiResult<ClearReport> {
    // (pk, session entry key, edited by the owner after seeding)
    let rows: Vec<(i64, Option<String>, bool)> = sqlx::query_as(
        "SELECT i.pk, CASE WHEN i.source = 'claude_code' THEN i.source_ref END, \
         EXISTS (SELECT 1 FROM item_rev r WHERE r.item_pk = i.pk AND r.actor <> 'hook' AND r.rev_at > i.demo_at) \
         FROM item i WHERE i.demo_at IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;

    let mut tag_ids: Vec<i64> = Vec::new();
    let mut sessions: Vec<String> = Vec::new();
    for (pk, source_ref, _) in &rows {
        let ids: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM item_tag WHERE item_pk = ?1")
            .bind(pk)
            .fetch_all(&mut *conn)
            .await?;
        for id in ids {
            if !tag_ids.contains(&id) {
                tag_ids.push(id);
            }
        }
        if let Some((session, _)) = source_ref.as_deref().and_then(|r| r.rsplit_once('#'))
            && !sessions.iter().any(|s| s == session)
        {
            sessions.push(session.to_string());
        }
    }
    for session in &sessions {
        sqlx::query("DELETE FROM session_event WHERE session_id = ?1")
            .bind(session)
            .execute(&mut *conn)
            .await?;
    }
    let mut report = ClearReport {
        removed: 0,
        moved_to_trash: 0,
    };
    let now = fmt_ts(now_ms());
    for (pk, _, edited) in &rows {
        if *edited {
            // Keep the owner's work: an ordinary item in the trash, cut loose from the
            // sample session (its events are gone, so the fold must not look for it again).
            sqlx::query(
                "UPDATE item SET demo_at = NULL, source_ref = NULL, pending_md = NULL, \
                 deleted_at = COALESCE(deleted_at, ?2), updated_at = MAX(updated_at, ?2) WHERE pk = ?1",
            )
            .bind(pk)
            .bind(&now)
            .execute(&mut *conn)
            .await?;
            report.moved_to_trash += 1;
        } else {
            // Revisions, tag rows and links go with the item (ON DELETE CASCADE); an item of
            // the owner's filed under a sample page or task moves to the top level.
            sqlx::query("DELETE FROM item WHERE pk = ?1").bind(pk).execute(&mut *conn).await?;
            report.removed += 1;
        }
    }
    for id in tag_ids {
        sqlx::query("DELETE FROM tag WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM item_tag WHERE tag_id = ?1)")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(report)
}

// ---------------------------------------------------------------------------------------
// Sample sessions
// ---------------------------------------------------------------------------------------

struct Narr {
    summary: &'static str,
    done: &'static [&'static str],
    decisions: &'static [(&'static str, &'static str)],
    tests_note: Option<&'static str>,
    remaining: &'static [&'static str],
    tags: &'static [&'static str],
}

/// One step of a sample session. The first number is the minutes since the previous step;
/// five or more start a new active span.
enum Step {
    Prompt(i64, &'static str),
    Edit(i64, &'static str),
    Bash(i64, &'static str, &'static str),
    Test(i64, &'static str, &'static str, &'static str),
    Fail(i64, &'static str, i64, &'static str, bool),
    /// Last assistant message and the subjects of commits made since the previous stop.
    Stop(i64, &'static str, &'static [&'static str]),
    Note(i64, Narr),
    End(i64, &'static str),
    /// The owner edits the entry body by hand at this point (locks `body_md`).
    OwnerEdit(&'static str),
}

struct DemoSession {
    key: &'static str,
    /// Days relative to today (0 = today) and local start time. For today the start is
    /// instead `minutes_ago` before now.
    day: i64,
    hour: i8,
    minute: i8,
    minutes_ago: Option<i64>,
    project: &'static str,
    branch: &'static str,
    task: Option<&'static str>,
    steps: Vec<Step>,
}

fn fake_sha(seed: &str, n: usize) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in seed.bytes().chain(n.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:07x}", h & 0xfff_ffff)
}

/// Turn the steps of a sample session into hook events, split at `OwnerEdit` markers.
fn build_events(s: &DemoSession, start_ms: i64) -> Vec<(Vec<SessionEvent>, Option<&'static str>)> {
    let mut batches: Vec<(Vec<SessionEvent>, Option<&'static str>)> = Vec::new();
    let mut events: Vec<SessionEvent> = Vec::new();
    let mut t = start_ms;
    let mut head = fake_sha(s.key, 0);
    let mut commit_no = 0usize;
    let mut edited: Vec<&'static str> = Vec::new();
    events.push(SessionEvent::new(
        k::SESSION_START,
        t,
        json!({"source": "startup", "project": s.project, "git_root_name": s.project, "branch": s.branch, "head_sha": head, "model": "claude-sample"}),
    ));
    for step in &s.steps {
        match step {
            Step::Prompt(dt, text) => {
                t += dt * 60_000;
                events.push(SessionEvent::new(k::PROMPT, t, json!({"text": text})));
            }
            Step::Edit(dt, path) => {
                t += dt * 60_000;
                if !edited.contains(path) {
                    edited.push(path);
                }
                events.push(SessionEvent::new(
                    k::FILE_EDIT,
                    t,
                    json!({"tool": "Edit", "path": path, "agent": false}),
                ));
            }
            Step::Bash(dt, cmd, desc) => {
                t += dt * 60_000;
                events.push(SessionEvent::new(
                    k::BASH,
                    t,
                    json!({"command": cmd, "description": desc, "test": null}),
                ));
            }
            Step::Test(dt, cmd, status, summary) => {
                t += dt * 60_000;
                events.push(SessionEvent::new(
                    k::BASH,
                    t,
                    json!({"command": cmd, "description": "테스트 실행", "test": {"status": status, "summary": summary}}),
                ));
            }
            Step::Fail(dt, cmd, code, line, is_test) => {
                t += dt * 60_000;
                events.push(SessionEvent::new(
                    k::BASH_FAILED,
                    t,
                    json!({"command": cmd, "exit_code": code, "error_first_line": line, "is_test": is_test}),
                ));
            }
            Step::Stop(dt, message, commit_subjects) => {
                t += dt * 60_000;
                let commits: Vec<Value> = commit_subjects
                    .iter()
                    .map(|subject| {
                        commit_no += 1;
                        head = fake_sha(s.key, commit_no);
                        json!({"sha": head, "subject": subject})
                    })
                    .collect();
                // Files stay "modified" until a commit is made.
                let git_status: Vec<Value> = if commits.is_empty() {
                    edited.iter().map(|p| json!({"path": p, "status": "M"})).collect()
                } else {
                    Vec::new()
                };
                events.push(SessionEvent::new(
                    k::STOP,
                    t,
                    json!({"last_assistant_message": message, "git_status": git_status, "commits": commits, "head_sha": head}),
                ));
            }
            Step::Note(dt, n) => {
                t += dt * 60_000;
                let mut tags: Vec<&str> = n.tags.to_vec();
                tags.push(DEMO_TAG);
                let decisions: Vec<Value> = n.decisions.iter().map(|(c, r)| json!({"choice": c, "reason": r})).collect();
                events.push(SessionEvent::new(
                    k::NARRATIVE,
                    t,
                    json!({"summary": n.summary, "done": n.done, "decisions": decisions, "tests_note": n.tests_note, "remaining": n.remaining, "tags": tags}),
                ));
            }
            Step::End(dt, reason) => {
                t += dt * 60_000;
                events.push(SessionEvent::new(k::SESSION_END, t, json!({"reason": reason})));
            }
            Step::OwnerEdit(text) => {
                batches.push((std::mem::take(&mut events), Some(text)));
            }
        }
    }
    batches.push((events, None));
    batches
}

fn demo_sessions() -> Vec<DemoSession> {
    use Step::*;
    let s = |key, day, hour, minute, project, branch, task, steps| DemoSession {
        key,
        day,
        hour,
        minute,
        minutes_ago: None,
        project,
        branch,
        task,
        steps,
    };
    vec![
        // ----- 6 days ago ------------------------------------------------------------
        s(
            "shop-pagination",
            -6,
            9,
            40,
            "shop-api",
            "feat/order-pagination",
            Some("s-page"),
            vec![
                Prompt(1, "주문 목록 API에 커서 기반 페이지네이션을 넣어줘. 지금은 전부 반환해서 느려."),
                Edit(3, "src/orders/list.rs"),
                Edit(2, "src/orders/cursor.rs"),
                Bash(2, "cargo check", "컴파일 확인"),
                Edit(3, "tests/orders_list.rs"),
                Test(3, "cargo test orders_list", "passed", "test result: ok. 9 passed; 0 failed"),
                Stop(1, "커서 기반 페이지네이션을 추가했고 테스트 9개가 통과합니다.", &[]),
                Prompt(9, "limit 기본값은 50, 최대 200으로 해줘. 그리고 커밋까지."),
                Edit(2, "src/orders/list.rs"),
                Test(2, "cargo test orders_list", "passed", "test result: ok. 11 passed; 0 failed"),
                Bash(1, "git commit -am \"feat(orders): 커서 기반 페이지네이션\"", "커밋"),
                Stop(
                    1,
                    "limit 기본값과 최대값을 적용하고 커밋했습니다.",
                    &["feat(orders): 커서 기반 페이지네이션"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "주문 목록 API에 커서 기반 페이지네이션 추가",
                        done: &[
                            "`GET /orders` 에 `cursor`, `limit` 파라미터 추가",
                            "커서는 `(created_at, id)` 를 base64로 인코딩",
                            "limit 기본 50, 최대 200",
                        ],
                        decisions: &[
                            ("offset 대신 커서 방식", "주문이 계속 추가되는 목록이라 offset은 페이지가 밀린다"),
                            ("커서에 id를 함께 넣음", "같은 시각에 생성된 주문의 순서를 고정하기 위해"),
                        ],
                        tests_note: Some("경계값(빈 목록, 마지막 페이지, limit 초과) 테스트를 추가했다."),
                        remaining: &["관리자 화면의 주문 목록도 새 파라미터로 바꾸기"],
                        tags: &["api", "주문"],
                    },
                ),
                End(2, "prompt_input_exit"),
            ],
        ),
        s(
            "workspace-schema",
            -6,
            14,
            10,
            "workspace",
            "main",
            Some("h-schema"),
            vec![
                Prompt(1, "설계 문서 6절대로 SQLite 스키마와 첫 마이그레이션을 만들어줘."),
                Edit(4, "crates/server/migrations/0001_init.sql"),
                Edit(3, "crates/server/src/db.rs"),
                Bash(2, "cargo check -p workspace-server", "컴파일 확인"),
                Stop(2, "item, tag, link, item_rev 테이블과 FTS5 색인을 만들었습니다.", &[]),
                Prompt(12, "WAL 모드랑 외래 키도 켜줘. 쓰기 연결은 하나만 쓰도록."),
                Edit(3, "crates/server/src/db.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server db::",
                    "passed",
                    "test result: ok. 4 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(db): 스키마와 마이그레이션\"", "커밋"),
                Stop(
                    1,
                    "WAL, 외래 키, 단일 쓰기 연결을 적용했습니다.",
                    &["feat(db): 스키마와 마이그레이션"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "SQLite 스키마 초안과 첫 마이그레이션 작성",
                        done: &[
                            "`item` 한 테이블에 page/task/block/entry/day 를 `kind` 로 구분",
                            "FTS5 trigram 외부 콘텐츠 색인과 동기화 트리거",
                            "WAL 모드, 외래 키, 쓰기 연결 1개 + 읽기 풀",
                        ],
                        decisions: &[
                            (
                                "쓰기 연결을 하나로 제한",
                                "SQLite는 쓰기가 한 번에 하나라서 서버 안에서 경쟁할 이유가 없다",
                            ),
                            ("시각은 고정 폭 문자열로 저장", "문자열 비교만으로 시간 순서가 맞는다"),
                        ],
                        tests_note: None,
                        remaining: &["마이그레이션 되돌리기 정책 정하기"],
                        tags: &["db", "설계"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        // ----- 5 days ago ------------------------------------------------------------
        s(
            "shop-cancel-stock",
            -5,
            10,
            5,
            "shop-api",
            "fix/cancel-restock",
            Some("s-cancel"),
            vec![
                Prompt(
                    1,
                    "주문을 취소해도 재고가 안 돌아온다는 버그 리포트가 있어. 재현 테스트부터 만들어줘.",
                ),
                Edit(3, "tests/order_cancel.rs"),
                Test(2, "cargo test order_cancel", "failed", "test result: FAILED. 3 passed; 1 failed"),
                Stop(
                    1,
                    "재현 테스트를 만들었고 예상대로 실패합니다. 부분 취소일 때 재고 복원이 빠져 있습니다.",
                    &[],
                ),
                Prompt(6, "원인 고쳐줘."),
                Edit(3, "src/orders/cancel.rs"),
                Edit(2, "src/inventory/restock.rs"),
                Test(3, "cargo test order_cancel", "passed", "test result: ok. 4 passed; 0 failed"),
                Bash(1, "git commit -am \"fix(orders): 부분 취소 시 재고 복원\"", "커밋"),
                Stop(
                    1,
                    "부분 취소 경로에서 재고 복원을 호출하도록 고쳤습니다.",
                    &["fix(orders): 부분 취소 시 재고 복원"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "주문 부분 취소 시 재고가 복원되지 않는 버그 수정",
                        done: &[
                            "재현 테스트 `partial_cancel_restocks` 추가",
                            "`cancel_items` 가 `restock` 을 호출하도록 수정",
                        ],
                        decisions: &[(
                            "재고 복원을 같은 트랜잭션에서 처리",
                            "취소는 됐는데 재고만 안 돌아오는 중간 상태를 없애기 위해",
                        )],
                        tests_note: Some("처음에는 재현 테스트가 실패했고, 수정 뒤 4개 모두 통과했다."),
                        remaining: &["이미 잘못 취소된 주문의 재고 보정 스크립트"],
                        tags: &["버그", "주문"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "workspace-login",
            -5,
            15,
            0,
            "workspace",
            "main",
            Some("h-login"),
            vec![
                Prompt(
                    1,
                    "계정 하나짜리 로그인을 만들어줘. argon2id, 쿠키 세션, API 토큰은 SHA-256으로 저장.",
                ),
                Edit(4, "crates/server/src/auth.rs"),
                Edit(3, "crates/server/src/app.rs"),
                Bash(2, "cargo check -p workspace-server", "컴파일 확인"),
                Edit(4, "crates/server/tests/api.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server auth",
                    "passed",
                    "test result: ok. 6 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(auth): 로그인과 토큰\"", "커밋"),
                Stop(
                    1,
                    "로그인, 로그아웃, 토큰 인증과 Origin 검사를 구현했습니다.",
                    &["feat(auth): 로그인과 토큰"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "단일 계정 로그인과 쿠키 세션 구현",
                        done: &[
                            "`kjko-workspace set-password` 로만 계정을 만든다",
                            "세션 쿠키는 HttpOnly, SameSite=Lax",
                            "쿠키로 온 변경 요청은 Origin 이 Host 와 같아야 한다",
                        ],
                        decisions: &[("세션 값은 해시만 저장", "데이터베이스가 유출돼도 로그인 상태를 훔칠 수 없다")],
                        tests_note: Some("401, 잘못된 Origin, 로그아웃 뒤 접근을 테스트로 확인했다."),
                        remaining: &["로그인 시도 제한은 완성 단계에서"],
                        tags: &["인증"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "blog-question",
            -5,
            20,
            30,
            "blog",
            "main",
            None,
            vec![
                Prompt(1, "이 Hugo 설정에서 baseURL 은 어디에 쓰이는 거야?"),
                Stop(
                    1,
                    "baseURL 은 절대 경로 링크와 RSS, sitemap 을 만들 때 사이트의 기준 주소로 쓰입니다.",
                    &[],
                ),
                End(2, "prompt_input_exit"),
            ],
        ),
        // ----- 4 days ago ------------------------------------------------------------
        s(
            "workspace-crud",
            -4,
            9,
            30,
            "workspace",
            "main",
            Some("h-crud"),
            vec![
                Prompt(
                    1,
                    "항목 CRUD와 수정 이력을 만들어줘. 수정할 때마다 이전 상태를 item_rev 에 남겨야 해.",
                ),
                Edit(4, "crates/server/src/items.rs"),
                Edit(4, "crates/server/src/items.rs"),
                Bash(2, "cargo check -p workspace-server", "컴파일 확인"),
                Edit(3, "crates/server/tests/api.rs"),
                Test(
                    4,
                    "cargo test -p workspace-server items",
                    "passed",
                    "test result: ok. 12 passed; 0 failed",
                ),
                Stop(1, "생성, 조회, 수정, 소프트 삭제, 복원, 이력 조회와 이력 복원을 만들었습니다.", &[]),
                Prompt(15, "If-Match 로 동시 수정 충돌도 잡아줘."),
                Edit(3, "crates/server/src/items.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server items",
                    "passed",
                    "test result: ok. 14 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(items): CRUD, 이력, 충돌 감지\"", "커밋"),
                Stop(
                    1,
                    "If-Match 가 맞지 않으면 409 와 현재 항목을 돌려줍니다.",
                    &["feat(items): CRUD, 이력, 충돌 감지"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "항목 CRUD와 수정 이력, 충돌 감지 구현",
                        done: &[
                            "수정 전에 항상 이력을 먼저 남긴다",
                            "삭제는 휴지통(소프트 삭제), 하위 항목도 함께",
                            "`If-Match: <updated_at>` 가 다르면 409",
                        ],
                        decisions: &[(
                            "이력은 변경 전 상태 전체를 저장",
                            "차이만 저장하면 복원이 복잡해지고 개인용이라 용량 부담이 작다",
                        )],
                        tests_note: None,
                        remaining: &[],
                        tags: &["api"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "shop-webhook",
            -4,
            13,
            40,
            "shop-api",
            "feat/webhook-signature",
            Some("s-webhook"),
            vec![
                Prompt(1, "결제 웹훅에 서명 검증을 넣어줘. 지금은 아무나 호출할 수 있어."),
                Edit(4, "src/payments/webhook.rs"),
                Edit(2, "src/payments/signature.rs"),
                Fail(
                    2,
                    "cargo clippy -- -D warnings",
                    101,
                    "error: this function has too many arguments (8/7)",
                    false,
                ),
                Edit(3, "src/payments/webhook.rs"),
                Bash(2, "cargo clippy -- -D warnings", "린트 확인"),
                Edit(3, "tests/webhook_signature.rs"),
                Test(3, "cargo test webhook", "passed", "test result: ok. 7 passed; 0 failed"),
                Bash(1, "git commit -am \"feat(payments): 웹훅 서명 검증\"", "커밋"),
                Stop(
                    1,
                    "HMAC-SHA256 서명과 타임스탬프 허용 범위를 검사합니다.",
                    &["feat(payments): 웹훅 서명 검증"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "결제 웹훅 서명 검증 추가",
                        done: &[
                            "HMAC-SHA256 서명 검사",
                            "타임스탬프가 5분 넘게 차이 나면 거부",
                            "검증 실패는 401, 본문은 로그에 남기지 않음",
                        ],
                        decisions: &[
                            ("비교는 상수 시간 함수로", "응답 시간으로 서명을 추측하는 공격을 막기 위해"),
                            ("인자를 구조체로 묶음", "clippy 의 인자 개수 경고를 계기로 정리했다"),
                        ],
                        tests_note: Some("올바른 서명, 틀린 서명, 오래된 타임스탬프, 헤더 없음 네 가지를 확인했다."),
                        remaining: &["운영 환경 시크릿 교체 절차 문서화"],
                        tags: &["보안", "결제"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "blog-tags",
            -4,
            21,
            10,
            "blog",
            "main",
            None,
            vec![
                Prompt(1, "태그 페이지 템플릿이 글 목록 템플릿이랑 거의 같아. 공통 부분을 partial 로 빼줘."),
                Edit(3, "layouts/partials/post-list.html"),
                Edit(2, "layouts/taxonomy/tag.html"),
                Edit(2, "layouts/_default/list.html"),
                Bash(2, "hugo --minify", "사이트 빌드"),
                Stop(1, "공통 목록을 partial 로 분리했고 빌드 결과는 이전과 같습니다.", &[]),
                Note(
                    1,
                    Narr {
                        summary: "블로그 태그 페이지와 글 목록의 공통 템플릿 분리",
                        done: &["`post-list.html` partial 추가", "태그 페이지와 기본 목록이 같은 partial 사용"],
                        decisions: &[],
                        tests_note: None,
                        remaining: &["태그 페이지에 글 개수 표시"],
                        tags: &["블로그"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        // ----- 3 days ago ------------------------------------------------------------
        s(
            "workspace-fold",
            -3,
            10,
            0,
            "workspace",
            "main",
            Some("h-fold"),
            vec![
                Prompt(
                    1,
                    "훅 이벤트를 일지 칸으로 접는 로직을 workspace-core 에 만들어줘. 5분 이상 쉬면 활동 구간을 나눠.",
                ),
                Edit(4, "crates/core/src/fold.rs"),
                Edit(4, "crates/core/src/fold.rs"),
                Edit(3, "crates/core/src/time.rs"),
                Test(
                    3,
                    "cargo test -p workspace-core fold",
                    "failed",
                    "test result: FAILED. 7 passed; 2 failed",
                ),
                Stop(1, "기본 접기는 되지만 새벽 4시 경계 테스트 2개가 실패합니다.", &[]),
                Prompt(8, "하루 경계는 시간대 기준으로 4시간을 빼고 날짜를 구해야 해. 고쳐줘."),
                Edit(3, "crates/core/src/time.rs"),
                Test(
                    2,
                    "cargo test -p workspace-core fold",
                    "passed",
                    "test result: ok. 9 passed; 0 failed",
                ),
                Stop(1, "경계 계산을 고쳤고 테스트가 모두 통과합니다.", &[]),
                Prompt(20, "사소한 세션 규칙이랑 서술 없는 경우도 넣어줘."),
                Edit(4, "crates/core/src/fold.rs"),
                Test(3, "cargo test -p workspace-core", "passed", "test result: ok. 31 passed; 0 failed"),
                Bash(1, "git commit -am \"feat(core): 이벤트 접기\"", "커밋"),
                Stop(
                    1,
                    "사소한 세션 규칙과 서술 없는 칸 처리를 추가했습니다.",
                    &["feat(core): 이벤트 접기"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "훅 이벤트를 일지 칸으로 접는 로직과 테스트",
                        done: &[
                            "세션의 이벤트 전체를 날짜별 칸으로 접는다",
                            "5분 이상 쉬면 활동 구간을 나눈다",
                            "파일 수정·명령이 없고 프롬프트가 2개 미만이면 사소한 세션",
                            "서술이 없으면 마지막 답변을 요약에 넣는다",
                        ],
                        decisions: &[
                            (
                                "접기는 시계와 데이터베이스를 보지 않는 순수 함수",
                                "같은 이벤트로 언제든 다시 만들 수 있어야 양식을 바꿀 수 있다",
                            ),
                            ("하루 경계는 새벽 4시", "자정을 넘긴 작업이 같은 날 일지에 남는다"),
                        ],
                        tests_note: Some("경계 시각(03:59:59, 04:00:00) 테스트가 처음에 실패해서 계산을 고쳤다."),
                        remaining: &["접기 벤치마크 추가"],
                        tags: &["fold", "테스트"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "shop-shipping",
            -3,
            16,
            20,
            "shop-api",
            "refactor/shipping-fee",
            Some("s-ship"),
            vec![
                Prompt(
                    1,
                    "배송비 계산이 주문 생성, 장바구니, 견적 세 군데에 복사돼 있어. 한 곳으로 모아줘.",
                ),
                Edit(4, "src/shipping/fee.rs"),
                Edit(3, "src/orders/create.rs"),
                Edit(2, "src/cart/summary.rs"),
                Test(3, "cargo test shipping", "unknown", ""),
                Stop(
                    1,
                    "배송비 계산을 `shipping::fee` 로 모았습니다. 견적 쪽은 무료 배송 기준이 달라 아직 옮기지 않았습니다.",
                    &[],
                ),
                Prompt(7, "견적 쪽은 왜 기준이 다른지 주석으로 남겨줘."),
                Edit(2, "src/quotes/estimate.rs"),
                Stop(
                    1,
                    "견적은 사업자 고객 기준(10만원)을 쓰기 때문에 다르다는 주석을 남겼습니다. 통합은 기준을 정한 뒤에 하는 것이 안전합니다.",
                    &[],
                ),
            ],
        ),
        // ----- 2 days ago ------------------------------------------------------------
        s(
            "workspace-search",
            -2,
            9,
            50,
            "workspace",
            "main",
            Some("h-search"),
            vec![
                Prompt(1, "한국어 검색을 만들어줘. trigram 은 2글자를 못 찾으니까 LIKE 로 보조해야 해."),
                Edit(4, "crates/core/src/query.rs"),
                Edit(4, "crates/server/src/search.rs"),
                Test(
                    3,
                    "cargo test -p workspace-core query",
                    "passed",
                    "test result: ok. 14 passed; 0 failed",
                ),
                Edit(3, "crates/server/tests/api.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server search",
                    "passed",
                    "test result: ok. 8 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(search): trigram + 짧은 검색어 보조\"", "커밋"),
                Stop(
                    1,
                    "`회의` 같은 2글자 검색어와 `auth.rs`, `handle_login` 같은 식별자를 모두 찾습니다.",
                    &["feat(search): trigram + 짧은 검색어 보조"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "한국어 검색: FTS5 trigram + 2글자 검색어 LIKE 보조",
                        done: &[
                            "입력 전체를 먼저 따옴표 구문 하나로 검색",
                            "결과가 없으면 공백으로 나눠 3글자 이상은 MATCH, 1~2글자는 LIKE",
                            "발췌는 서버에서 만들고 강조 위치를 제어 문자로 표시",
                        ],
                        decisions: &[
                            ("검색어는 항상 따옴표로 감싼다", "`auth.rs` 를 그대로 넣으면 FTS5 문법 오류가 난다"),
                            ("발췌를 Rust에서 생성", "trigram 색인의 snippet() 은 길이가 짧고 강조가 부정확하다"),
                        ],
                        tests_note: Some("`회의`, `회의록`, `간트 차트`, `auth.rs`, 큰따옴표가 든 검색어를 테스트했다."),
                        remaining: &["항목 2만 개에서 2글자 검색 속도 재기"],
                        tags: &["검색", "한국어"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "workspace-timeline",
            -2,
            14,
            30,
            "workspace",
            "main",
            Some("h-views"),
            vec![
                Prompt(1, "타임테이블 API를 만들어줘. 세션 칸은 활동 구간마다 상자 하나로."),
                Edit(4, "crates/server/src/views.rs"),
                Bash(2, "cargo check -p workspace-server", "컴파일 확인"),
                Edit(3, "crates/server/tests/api.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server timeline",
                    "passed",
                    "test result: ok. 3 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(views): 타임테이블\"", "커밋"),
                Stop(1, "계획 블록과 세션의 실제 구간을 함께 돌려줍니다.", &["feat(views): 타임테이블"]),
                Note(
                    1,
                    Narr {
                        summary: "타임테이블 API: 계획 블록과 세션의 실제 활동 구간",
                        done: &[
                            "블록은 상자 하나, 세션 칸은 활동 구간마다 상자 하나",
                            "세션 구간은 `actual: true`, `editable: false`",
                        ],
                        decisions: &[(
                            "구간은 facts 에서 그대로 읽는다",
                            "화면이 따로 계산하지 않아도 일지와 타임테이블이 항상 일치한다",
                        )],
                        tests_note: None,
                        remaining: &["간트 API"],
                        tags: &["api", "타임테이블"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "shop-stats-slow",
            -2,
            19,
            40,
            "shop-api",
            "main",
            None,
            vec![
                Prompt(1, "주문 통계 화면이 5초씩 걸려. 어떤 쿼리가 느린지 찾아줘."),
                Bash(
                    2,
                    "psql shop -c \"EXPLAIN ANALYZE SELECT date_trunc('day', created_at), count(*) FROM orders GROUP BY 1\"",
                    "실행 계획 확인",
                ),
                Bash(3, "psql shop -c \"\\d orders\"", "색인 확인"),
                Edit(4, "migrations/20_orders_created_at_idx.sql"),
                Test(3, "cargo test stats", "unknown", ""),
                Stop(
                    1,
                    "`orders.created_at` 에 색인이 없어 전체를 읽고 있었습니다. 색인 추가 마이그레이션을 만들었지만 운영 적용은 하지 않았습니다.",
                    &[],
                ),
                Note(
                    1,
                    Narr {
                        summary: "주문 통계 쿼리가 느린 원인 조사",
                        done: &[
                            "`EXPLAIN ANALYZE` 로 전체 테이블 읽기 확인",
                            "`orders(created_at)` 색인 추가 마이그레이션 작성",
                        ],
                        decisions: &[(
                            "운영 적용은 보류",
                            "테이블이 커서 색인 생성 중 잠금이 걸릴 수 있다. `CONCURRENTLY` 로 야간에 적용해야 한다",
                        )],
                        tests_note: Some("통계 테스트는 결과 요약이 출력되지 않아 통과 여부를 알 수 없다."),
                        remaining: &["야간에 색인 적용", "적용 뒤 통계 화면 응답 시간 다시 재기"],
                        tags: &["성능", "주문"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        // ----- yesterday -------------------------------------------------------------
        s(
            "workspace-gantt",
            -1,
            10,
            10,
            "workspace",
            "main",
            Some("h-views"),
            vec![
                Prompt(1, "간트 API와 의존 관계 순환 검사를 만들어줘."),
                Edit(4, "crates/server/src/views.rs"),
                Edit(3, "crates/server/src/meta.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server gantt",
                    "passed",
                    "test result: ok. 4 passed; 0 failed",
                ),
                Stop(1, "간트 응답과 순환 검사를 만들었습니다.", &[]),
                Note(
                    1,
                    Narr {
                        summary: "간트 API와 의존 관계 순환 검사",
                        done: &[
                            "태스크, 연결된 세션, 실제 시간 합계를 한 번에 반환",
                            "`depends_on` 링크를 추가할 때 재귀 질의로 순환 검사",
                        ],
                        decisions: &[("순환이면 409 `cycle`", "화면이 의존선을 되돌리고 이유를 보여줄 수 있다")],
                        tests_note: None,
                        remaining: &["부모·자식 관계의 순환 검사"],
                        tags: &["api", "간트"],
                    },
                ),
                OwnerEdit("> 직접 덧붙인 메모(샘플): 순환 검사는 태스크가 수천 개가 되면 느려질 수 있으니 나중에 한 번 재 보자."),
                Prompt(14, "부모를 자기 하위 항목으로 옮기는 것도 막아줘."),
                Edit(3, "crates/server/src/items.rs"),
                Test(
                    3,
                    "cargo test -p workspace-server",
                    "passed",
                    "test result: ok. 27 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat(views): 간트와 순환 검사\"", "커밋"),
                Stop(1, "parent_id 순환도 409 로 막습니다.", &["feat(views): 간트와 순환 검사"]),
                Note(
                    1,
                    Narr {
                        summary: "간트 API와 의존·상하위 순환 검사",
                        done: &["`parent_id` 를 자기 하위 항목으로 바꾸는 것도 거부"],
                        decisions: &[],
                        tests_note: Some("의존 순환(A→B→C→A)과 상하위 순환을 각각 테스트했다."),
                        remaining: &[],
                        tags: &["api", "간트"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "shop-cancel-tests",
            -1,
            15,
            0,
            "shop-api",
            "fix/cancel-restock",
            Some("s-cancel"),
            vec![
                Prompt(1, "주문 취소 API 통합 테스트를 보강해줘. 결제 환불까지 이어지는 흐름으로."),
                Edit(4, "tests/order_cancel_flow.rs"),
                Edit(3, "tests/support/payment_stub.rs"),
                Test(
                    3,
                    "cargo test order_cancel_flow",
                    "failed",
                    "test result: FAILED. 5 passed; 1 failed",
                ),
                Stop(
                    1,
                    "환불 실패 시 주문 상태가 `cancelled` 로 남는 문제가 테스트에서 드러났습니다. 아직 고치지 않았습니다.",
                    &[],
                ),
                Note(
                    1,
                    Narr {
                        summary: "주문 취소 통합 테스트 보강, 환불 실패 시 상태 문제 발견",
                        done: &[
                            "취소 → 재고 복원 → 환불 흐름의 통합 테스트 6개 작성",
                            "결제 스텁에 환불 실패 시나리오 추가",
                        ],
                        decisions: &[(
                            "실패하는 테스트를 그대로 남김",
                            "원인이 설계 문제(환불 실패 시 보상 처리)라 따로 논의가 필요하다",
                        )],
                        tests_note: Some("`refund_failure_keeps_order_pending` 1개가 실패한 채로 남아 있다."),
                        remaining: &["환불 실패 시 주문을 `cancel_pending` 으로 두는 방안 검토"],
                        tags: &["테스트", "주문"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        s(
            "blog-rss",
            -1,
            22,
            0,
            "blog",
            "main",
            None,
            vec![
                Prompt(1, "RSS 피드에 글 전체 대신 요약문만 나가게 해줘."),
                Edit(3, "layouts/_default/rss.xml"),
                Bash(2, "hugo --minify", "사이트 빌드"),
                Bash(1, "git commit -am \"feat: RSS 요약문\"", "커밋"),
                Stop(1, "RSS 항목의 description 에 요약문을 넣도록 바꿨습니다.", &["feat: RSS 요약문"]),
                Note(
                    1,
                    Narr {
                        summary: "블로그 RSS 피드에 요약문만 내보내도록 변경",
                        done: &["`rss.xml` 템플릿에서 `.Summary` 사용"],
                        decisions: &[],
                        tests_note: None,
                        remaining: &[],
                        tags: &["블로그"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        ),
        // ----- today (relative to now) -----------------------------------------------
        DemoSession {
            key: "workspace-seed",
            day: 0,
            hour: 0,
            minute: 0,
            minutes_ago: Some(170),
            project: "workspace",
            branch: "main",
            task: Some("h-web"),
            steps: vec![
                Prompt(1, "화면을 만들기 전에 볼 수 있는 샘플 데이터를 넣는 seed-demo 명령을 만들어줘."),
                Edit(4, "crates/server/src/seed.rs"),
                Edit(4, "crates/server/src/seed.rs"),
                Bash(2, "cargo run -p workspace-server -- seed-demo", "샘플 데이터 넣기"),
                Test(
                    3,
                    "cargo test -p workspace-server seed",
                    "passed",
                    "test result: ok. 2 passed; 0 failed",
                ),
                Bash(1, "git commit -am \"feat: seed-demo\"", "커밋"),
                Stop(
                    1,
                    "샘플 세션은 실제 수집 경로(ingest → fold)를 거쳐 만들어집니다.",
                    &["feat: seed-demo"],
                ),
                Note(
                    1,
                    Narr {
                        summary: "샘플 데이터 명령 seed-demo 작성",
                        done: &[
                            "일지 7일치, 문서 트리, 태스크, 시간 블록 샘플",
                            "모든 샘플에 태그 `샘플` 을 붙이고 `clear-demo` 로 지운다",
                        ],
                        decisions: &[(
                            "샘플 일지는 이벤트를 접어서 만든다",
                            "화면에서 보는 모양이 실제 자동 기록과 같아야 한다",
                        )],
                        tests_note: None,
                        remaining: &["웹 화면에서 샘플 확인"],
                        tags: &["샘플데이터"],
                    },
                ),
                End(1, "prompt_input_exit"),
            ],
        },
        DemoSession {
            key: "shop-order-filter",
            day: 0,
            hour: 0,
            minute: 0,
            minutes_ago: Some(55),
            project: "shop-api",
            branch: "feat/order-date-filter",
            task: Some("s-page"),
            steps: vec![
                Prompt(1, "주문 목록에 기간 필터(from, to)를 추가해줘."),
                Edit(3, "src/orders/list.rs"),
                Edit(3, "src/orders/filter.rs"),
                Test(3, "cargo test orders_list", "passed", "test result: ok. 14 passed; 0 failed"),
                Stop(1, "기간 필터를 추가했습니다. 시간대는 매장 기준으로 해석합니다.", &[]),
                Prompt(8, "to 는 그날 끝까지 포함되게 해줘."),
                Edit(2, "src/orders/filter.rs"),
                Test(2, "cargo test orders_list", "passed", "test result: ok. 15 passed; 0 failed"),
                Stop(1, "to 날짜의 23:59:59 까지 포함합니다.", &[]),
                Note(
                    1,
                    Narr {
                        summary: "주문 목록에 기간 필터 추가 (진행 중)",
                        done: &["`from`, `to` 날짜 파라미터 추가", "`to` 는 그날 끝까지 포함"],
                        decisions: &[("날짜는 매장 시간대로 해석", "운영자가 보는 하루와 맞아야 한다")],
                        tests_note: None,
                        remaining: &["커서 페이지네이션과 함께 쓸 때 색인 확인", "커밋"],
                        tags: &["api", "주문"],
                    },
                ),
            ],
        },
    ]
}

// ---------------------------------------------------------------------------------------
// seed-demo
// ---------------------------------------------------------------------------------------

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Insert the sample data (after removing any previous sample data).
pub async fn seed_demo(db: &Db, cfg: &Config) -> ApiResult<SeedReport> {
    let mut tx = db.begin().await?;
    clear_demo_tx(&mut tx).await?;
    let report = seed_tx(&mut tx, cfg).await?;
    tx.commit().await?;
    Ok(report)
}

async fn seed_tx(conn: &mut SqliteConnection, cfg: &Config) -> ApiResult<SeedReport> {
    let now = now_ms();
    let today = cfg.local_date(now);
    let internal = |what: &str| ApiError::Internal(format!("seed: {what}"));
    let date = |offset: i64| add_days(&today, offset).ok_or_else(|| internal("date"));
    let at = |offset: i64, hour: i8, minute: i8| -> ApiResult<String> {
        let d = add_days(&today, offset).ok_or_else(|| internal("date"))?;
        local_time_ms(&d, hour, minute, &cfg.tz)
            .map(workspace_core::time::fmt_ts)
            .ok_or_else(|| internal("time"))
    };
    let (day_start, _) = day_bounds(&today, &cfg.tz, cfg.day_boundary_hour).ok_or_else(|| internal("day bounds"))?;
    // Everything inserted from here to the end of this transaction is sample data (the
    // database has one writer, so no other row can appear in between).
    let last_pk_before: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(pk), 0) FROM item")
        .fetch_one(&mut *conn)
        .await?;

    // ----- pages ---------------------------------------------------------------------
    let mut pages = 0usize;
    let mut page_ids: Vec<String> = Vec::new();
    let page =
        async |conn: &mut SqliteConnection, title: &str, parent: Option<&str>, sort: f64, tags: &[&str], body: &str| -> ApiResult<String> {
            let mut all: Vec<&str> = tags.to_vec();
            all.push(DEMO_TAG);
            let rec = create_item_tx(
                conn,
                cfg,
                &obj(json!({"kind": "page", "title": title, "parent_id": parent, "sort_key": sort, "tags": all, "body_md": body})),
            )
            .await?;
            Ok(rec.id)
        };
    let root = page(conn, "workspace 시작하기 (샘플)", None, 1.0, &[], PAGE_START).await?;
    let notes = page(conn, "프로젝트 노트 (샘플)", Some(&root), 1.0, &[], PAGE_NOTES).await?;
    let design = page(conn, "workspace 설계 메모 (샘플)", Some(&notes), 1.0, &["설계"], PAGE_DESIGN).await?;
    let shop = page(conn, "shop-api 운영 메모 (샘플)", Some(&notes), 2.0, &["주문"], PAGE_SHOP).await?;
    let search = page(conn, "한국어 검색 메모 (샘플)", Some(&root), 2.0, &["검색", "한국어"], PAGE_SEARCH).await?;
    let meeting = page(conn, "주간 회의록 (샘플)", Some(&root), 3.0, &["회의"], PAGE_MEETING).await?;
    for id in [&root, &notes, &design, &shop, &search, &meeting] {
        page_ids.push(id.clone());
        pages += 1;
    }
    // Pages link to each other, so resolve `[[...]]` once all of them exist.
    for id in &page_ids {
        if let Some(rec) = items::load_by_id(conn, id).await? {
            items::sync_mentions(conn, &rec).await?;
        }
    }

    // ----- tasks ---------------------------------------------------------------------
    // (key, title, parent key, project, start day, end day, status, progress, depends on)
    type TaskRow = (
        &'static str,
        &'static str,
        Option<&'static str>,
        &'static str,
        i64,
        i64,
        &'static str,
        i64,
        &'static [&'static str],
    );
    let task_rows: [TaskRow; 13] = [
        ("h-root", "workspace 첫 버전 (샘플)", None, "workspace", -7, 7, "doing", 55, &[]),
        (
            "h-schema",
            "스키마와 마이그레이션",
            Some("h-root"),
            "workspace",
            -7,
            -6,
            "done",
            100,
            &[],
        ),
        (
            "h-login",
            "로그인과 세션",
            Some("h-root"),
            "workspace",
            -6,
            -5,
            "done",
            100,
            &["h-schema"],
        ),
        (
            "h-crud",
            "항목 CRUD와 이력",
            Some("h-root"),
            "workspace",
            -5,
            -4,
            "done",
            100,
            &["h-login"],
        ),
        (
            "h-fold",
            "이벤트 접기(fold)",
            Some("h-root"),
            "workspace",
            -4,
            -2,
            "done",
            100,
            &["h-crud"],
        ),
        (
            "h-search",
            "한국어 검색",
            Some("h-root"),
            "workspace",
            -3,
            -1,
            "doing",
            80,
            &["h-crud"],
        ),
        (
            "h-views",
            "타임테이블·간트 API",
            Some("h-root"),
            "workspace",
            -2,
            1,
            "doing",
            60,
            &["h-fold"],
        ),
        (
            "h-web",
            "웹 화면 붙이기",
            Some("h-root"),
            "workspace",
            0,
            5,
            "todo",
            5,
            &["h-search", "h-views"],
        ),
        ("s-root", "주문 API 개선 (샘플)", None, "shop-api", -6, 4, "doing", 45, &[]),
        (
            "s-page",
            "주문 목록 페이지네이션과 필터",
            Some("s-root"),
            "shop-api",
            -6,
            1,
            "doing",
            70,
            &[],
        ),
        (
            "s-cancel",
            "주문 취소 재고 복원 버그",
            Some("s-root"),
            "shop-api",
            -5,
            0,
            "doing",
            70,
            &["s-page"],
        ),
        ("s-webhook", "결제 웹훅 검증", Some("s-root"), "shop-api", -4, -3, "done", 100, &[]),
        (
            "s-ship",
            "배송비 계산 정리",
            Some("s-root"),
            "shop-api",
            -3,
            2,
            "doing",
            30,
            &["s-webhook"],
        ),
    ];
    let mut task_ids: HashMap<&str, String> = HashMap::new();
    for (idx, (key, title, parent, project, d0, d1, status, progress, _)) in task_rows.iter().enumerate() {
        let parent_id = parent.and_then(|p| task_ids.get(p).cloned());
        let rec = create_item_tx(
            conn,
            cfg,
            &obj(json!({
                "kind": "task", "title": title, "parent_id": parent_id, "project": project,
                "start_at": at(*d0, 9, 0)?, "end_at": at(*d1, 18, 0)?, "all_day": true,
                "status": status, "progress": progress, "sort_key": (idx + 1) as f64, "tags": [DEMO_TAG],
                "body_md": if parent.is_none() { "샘플 태스크입니다. 하위 태스크의 막대와 의존선, 연결된 세션을 간트에서 확인하세요.\n" } else { "" },
            })),
        )
        .await?;
        task_ids.insert(key, rec.id);
    }
    for (key, _, _, _, _, _, _, _, deps) in &task_rows {
        for dep in *deps {
            put_link_tx(conn, &task_ids[key], &task_ids[dep], Rel::DependsOn).await?;
        }
    }

    // ----- planned time blocks -------------------------------------------------------
    // (day, start h:m, end h:m, title, task key, project, extra tag)
    type BlockRow = (
        i64,
        (i8, i8),
        (i8, i8),
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
    );
    let block_rows: [BlockRow; 9] = [
        (-1, (10, 0), (12, 0), "간트 API 마무리", Some("h-views"), Some("workspace"), None),
        (
            -1,
            (15, 0),
            (16, 30),
            "주문 취소 테스트 보강",
            Some("s-cancel"),
            Some("shop-api"),
            None,
        ),
        (0, (9, 30), (11, 30), "웹 화면 연결 준비", Some("h-web"), Some("workspace"), None),
        (0, (13, 30), (15, 0), "주문 목록 기간 필터", Some("s-page"), Some("shop-api"), None),
        (0, (16, 0), (17, 0), "주간 회의", None, None, Some("회의")),
        (1, (10, 0), (12, 0), "웹 화면 붙이기: 일지", Some("h-web"), Some("workspace"), None),
        (1, (14, 0), (16, 0), "배송비 계산 정리", Some("s-ship"), Some("shop-api"), None),
        (
            2,
            (10, 0),
            (11, 30),
            "웹 화면 붙이기: 타임테이블",
            Some("h-web"),
            Some("workspace"),
            None,
        ),
        (2, (20, 0), (21, 0), "블로그 글 초안", None, Some("blog"), None),
    ];
    for (day, (sh, sm), (eh, em), title, task, project, tag) in &block_rows {
        let mut tags = vec![DEMO_TAG];
        tags.extend(tag.iter());
        create_item_tx(
            conn,
            cfg,
            &obj(json!({
                "kind": "block", "title": title, "parent_id": task.and_then(|t| task_ids.get(t).cloned()),
                "project": project, "start_at": at(*day, *sh, *sm)?, "end_at": at(*day, *eh, *em)?, "tags": tags,
            })),
        )
        .await?;
    }

    // ----- a day note and a hand-written entry ---------------------------------------
    create_item_tx(
        conn,
        cfg,
        &obj(json!({
            "kind": "day", "local_date": today, "title": "오늘 메모 (샘플)", "tags": [DEMO_TAG],
            "body_md": "- 오전: 웹 화면 연결 준비\n- 오후 4시: 주간 회의\n- 샘플 데이터는 `kjko-workspace clear-demo` 로 지울 수 있다\n",
        })),
    )
    .await?;
    let manual = create_item_tx(
        conn,
        cfg,
        &obj(json!({
            "kind": "entry", "title": "주간 회의 (샘플, 직접 작성)", "status": "final", "project": "workspace",
            "start_at": at(-2, 16, 30)?, "end_at": at(-2, 17, 15)?, "tags": [DEMO_TAG, "회의"],
            "body_md": "## 요약\n\n주간 회의. 첫 버전 범위를 다시 확인했다.\n\n## 최종 선택과 이유\n\n- **간트는 기성 부품 사용** — 직접 만들면 일정이 두 배가 된다\n\n## 남은 일\n\n- 타임테이블 화면 시안\n\n자세한 내용은 [[주간 회의록 (샘플)]] 참고.\n",
        })),
    )
    .await?;
    put_link_tx(conn, &manual.id, &task_ids["h-root"], Rel::Logs).await?;

    // ----- sessions through the real ingest path -------------------------------------
    let mut sessions = 0usize;
    let mut events_total = 0usize;
    let mut entry_ids: Vec<String> = Vec::new();
    for s in demo_sessions() {
        let start_ms = match s.minutes_ago {
            Some(ago) => {
                let start = now - ago * 60_000;
                // Too early in the journal day for this one: skip it rather than put it on yesterday.
                if start < day_start + 60_000 {
                    continue;
                }
                start
            }
            None => local_time_ms(&date(s.day)?, s.hour, s.minute, &cfg.tz).ok_or_else(|| internal("time"))?,
        };
        let session_id = format!("{DEMO_SESSION_PREFIX}{}", s.key);
        let mut ids: Vec<String> = Vec::new();
        for (events, owner_edit) in build_events(&s, start_ms) {
            events_total += events.len();
            let resp = ingest_tx(
                conn,
                cfg,
                &session_id,
                IngestRequest {
                    client_version: "seed-demo".into(),
                    events,
                },
            )
            .await?;
            ids = resp.entry_ids;
            if let (Some(text), Some(id)) = (owner_edit, ids.first()) {
                let current = items::load_by_id(conn, id).await?.ok_or(ApiError::NotFound)?;
                let body = format!("{}\n{}\n", current.body_md.trim_end(), text);
                patch_item_tx(conn, cfg, id, &obj(json!({"body_md": body})), None, "user").await?;
            }
        }
        for id in &ids {
            // Entries without a narrative get the sample tag here (not a user edit: no lock).
            if let Some(mut rec) = items::load_by_id(conn, id).await?
                && !rec.tags.iter().any(|t| t == DEMO_TAG)
            {
                rec.tags.push(DEMO_TAG.to_string());
                rec.tags.sort();
                items::update_item(conn, &mut rec, true).await?;
            }
            if let Some(task) = s.task {
                put_link_tx(conn, id, &task_ids[task], Rel::Logs).await?;
            }
        }
        entry_ids.extend(ids);
        sessions += 1;
    }

    // Stamp the sample rows. The stamp is the row's last change during seeding, so an edit
    // the owner makes later is recognisable as newer than the stamp.
    sqlx::query("UPDATE item SET demo_at = updated_at WHERE pk > ?1")
        .bind(last_pk_before)
        .execute(&mut *conn)
        .await?;

    Ok(SeedReport {
        today,
        pages,
        tasks: task_rows.len(),
        blocks: block_rows.len(),
        sessions,
        entries: entry_ids.len() + 1,
        events: events_total,
    })
}

// ---------------------------------------------------------------------------------------
// Sample page bodies
// ---------------------------------------------------------------------------------------

const PAGE_START: &str = r#"# workspace 시작하기

이 문서와 태그 `샘플` 이 붙은 모든 항목은 **샘플 데이터**입니다. 화면이 어떻게 보이는지 확인하기 위한 것이고, 실제 기록이 아닙니다.

## 들어 있는 것

- 일지: 최근 7일, 하루에 세션 칸 2~4개 (프로젝트 `workspace`, `shop-api`, `blog`)
- 문서: 이 문서를 뿌리로 하는 작은 트리
- 태스크: 두 프로젝트에 13개, 상하위와 의존 관계 포함
- 타임테이블: 오늘 앞뒤의 계획 블록과 세션의 실제 활동 구간

## 살펴볼 곳

1. 일지에서 어제 날짜의 "간트 API와 의존 관계 순환 검사" 칸: 본문을 직접 고친 뒤 새 서술이 도착한 상태(합치기 버튼)
2. 3일 전의 서술 없는 칸과 5일 전의 사소한 세션(기본으로 숨김)
3. 검색창에서 `회의`, `간트 차트`, `auth.rs`, `handle_login`

## 샘플 지우기

```sh
kjko-workspace clear-demo     # 태그 '샘플' 항목과 샘플 세션만 지운다
kjko-workspace seed-demo      # 다시 넣는다 (오늘 날짜 기준)
```

관련 문서: [[프로젝트 노트 (샘플)]], [[한국어 검색 메모 (샘플)]]
"#;

const PAGE_NOTES: &str = r#"# 프로젝트 노트

프로젝트별 메모를 모아 두는 곳.

- [[workspace 설계 메모 (샘플)]]
- [[shop-api 운영 메모 (샘플)]]

## 규칙

- 결정은 일지의 "최종 선택과 이유"에 남기고, 오래 볼 내용만 문서로 옮긴다.
- 문서 제목은 바꿔도 `[[링크]]` 는 저장할 때 다시 연결된다.
"#;

const PAGE_DESIGN: &str = r#"# workspace 설계 메모

## 한 줄 요약

모든 것이 `item` 테이블 한 곳에 있고, 일지·타임테이블·간트는 같은 테이블에 대한 질의 셋이다.

## 일지 한 칸의 두 층

| 층 | 누가 쓰나 | 내용 |
|---|---|---|
| 사실(`facts`) | 기계 | 활동 구간, 수정 파일, 명령, 테스트, 커밋 |
| 서술(`body_md`) | Claude, 사람이 수정 가능 | 요약, 한 일, 최종 선택과 이유, 테스트, 남은 일 |

## 로그인 처리

`handle_login` 은 `auth.rs` 에 있다. 비밀번호는 argon2id, 세션 값은 SHA-256 해시만 저장한다.

```sql
-- 하루 일지: 그 날짜의 칸을 시작 시간순으로
SELECT * FROM item
WHERE kind IN ('entry', 'day') AND local_date = '2026-12-09' AND deleted_at IS NULL
ORDER BY start_at;
```

## 아직 정하지 않은 것

- [ ] 마크다운 내보내기 폴더 구조
- [ ] 스냅샷 백업 주기

검색 관련 내용은 [[한국어 검색 메모 (샘플)]] 에 따로 정리했다.
"#;

const PAGE_SHOP: &str = r#"# shop-api 운영 메모

## 주문 목록 API

```sh
curl -s "https://shop.example.com/api/orders?limit=50&cursor=..." \
  -H "Authorization: Bearer $SHOP_TOKEN"
```

- `limit` 기본 50, 최대 200
- 다음 페이지는 응답의 `next_cursor` 를 그대로 넘긴다

## 알려진 문제

1. 환불이 실패해도 주문이 `cancelled` 로 남는다 (통합 테스트 1개 실패 중)
2. 주문 통계 화면이 느리다: `orders(created_at)` 색인을 야간에 적용할 것

## 배포 순서

1. 마이그레이션
2. API 서버
3. 관리자 화면
"#;

const PAGE_SEARCH: &str = r#"# 한국어 검색 메모

## 왜 trigram 인가

형태소 분석 없이 한국어 부분 문자열을 찾으려면 글자 3개씩 잘라 색인하는 방식이 가장 단순하다. `회의록` 으로 "주간회의록정리"를 찾을 수 있다.

## 한계와 보완

- 2글자 검색어(`회의`, `버그`)는 색인으로 못 찾는다 → `LIKE '%회의%'` 로 훑는다
- `간트차트` 와 `간트 차트` 는 다른 문자열이다
- 검색어는 항상 따옴표로 감싼다. 그렇지 않으면 `auth.rs` 같은 입력이 문법 오류가 된다

```rust
// 3글자 이상은 MATCH, 1~2글자는 LIKE
let plan = workspace_core::search_query::parse_query("로그인 버그 auth.rs");
assert_eq!(plan.long_terms, ["로그인", "auth.rs"]);
assert_eq!(plan.short_terms, ["버그"]);
```

설계 전체는 [[workspace 설계 메모 (샘플)]] 참고.
"#;

const PAGE_MEETING: &str = r#"# 주간 회의록

## 이번 주 회의

- 참석: 혼자 (개인 프로젝트 회고)
- 안건: workspace 첫 버전 범위, shop-api 주문 취소 버그

### 결정

- 간트 차트는 기성 부품을 쓴다
- 주문 취소의 환불 실패 처리는 다음 주에 설계부터 다시 한다

### 할 일

- [ ] 타임테이블 화면 시안
- [ ] 환불 실패 보상 처리 방안 정리
- [x] 샘플 데이터 넣기

## 지난 회의

- 한국어 검색은 trigram 으로 시작하고, 느려지면 2글자용 보조 색인을 추가하기로 했다.
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_sessions_have_unique_keys_and_valid_structure() {
        let sessions = demo_sessions();
        assert!(sessions.len() >= 16);
        let mut keys: Vec<&str> = sessions.iter().map(|s| s.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), sessions.len());
        for s in &sessions {
            let batches = build_events(s, 1_800_000_000_000);
            assert!(!batches.is_empty());
            let all: Vec<&SessionEvent> = batches.iter().flat_map(|(e, _)| e.iter()).collect();
            assert_eq!(all[0].kind, "session_start");
            // Timestamps never go backwards.
            assert!(all.windows(2).all(|w| w[0].ts <= w[1].ts), "{}", s.key);
        }
    }

    #[test]
    fn fake_shas_look_like_short_hashes() {
        let a = fake_sha("x", 1);
        assert_eq!(a.len(), 7);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, fake_sha("x", 2));
    }
}
