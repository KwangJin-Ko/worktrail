//! Rough performance check against the targets of design section 12. Ignored by default
//! because it inserts 20,000 items; run it with
//! `cargo test -p workspace-server --release --test perf -- --ignored --nocapture`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::json;
use std::time::Instant;
use tower::ServiceExt;
use workspace_core::time::fmt_ts;
use workspace_core::{IngestRequest, Kind, SessionEvent};
use workspace_server::config::Config;
use workspace_server::db::Db;
use workspace_server::ingest::ingest_tx;
use workspace_server::items::{ItemRec, insert_item};
use workspace_server::router::{AppState, build_app};
use workspace_server::{auth, demo_data};

const WORDS: [&str; 24] = [
    "회의",
    "버그",
    "로그인",
    "간트",
    "차트",
    "타임테이블",
    "검색",
    "색인",
    "배포",
    "주문",
    "결제",
    "환불",
    "테스트",
    "리팩터링",
    "문서",
    "일정",
    "설계",
    "마이그레이션",
    "세션",
    "토큰",
    "handle_login",
    "auth.rs",
    "cargo",
    "SQLite",
];

/// Small deterministic generator so every run measures the same data.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
    fn text(&mut self, words: usize) -> String {
        let mut out = String::new();
        for i in 0..words {
            if i > 0 {
                out.push(if i % 12 == 0 { '\n' } else { ' ' });
            }
            out.push_str(WORDS[self.next() % WORDS.len()]);
        }
        out
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[tokio::test]
#[ignore]
async fn timings_with_20k_items() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::default()
    };
    let db = Db::open(&cfg.db_path()).await.unwrap();
    let token = auth::create_token(&db, "perf").await.unwrap();

    // 20,000 items of about 1.5 KB each, spread over ~550 journal days.
    let mut rng = Lcg(42);
    let base = workspace_core::time::parse_ts("2025-06-01T00:00:00Z").unwrap();
    let started = Instant::now();
    let mut tx = db.begin().await.unwrap();
    let mut bytes = 0usize;
    for i in 0..20_000i64 {
        let kind = if i % 3 == 0 { Kind::Page } else { Kind::Entry };
        let mut rec = ItemRec::blank(kind);
        rec.title = rng.text(4);
        rec.body_md = rng.text(180);
        bytes += rec.title.len() + rec.body_md.len();
        let ts = base + i * 40 * 60_000;
        rec.start_at = Some(fmt_ts(ts));
        rec.end_at = Some(fmt_ts(ts + 30 * 60_000));
        rec.local_date = Some(cfg.local_date(ts));
        rec.project = Some(["workspace", "shop-api", "blog"][(i % 3) as usize].to_string());
        rec.tags = vec![WORDS[(i % 7) as usize].to_string()];
        rec.created_at = fmt_ts(ts);
        rec.updated_at = fmt_ts(ts);
        insert_item(&mut tx, &mut rec).await.unwrap();
    }
    // One real session entry on a known day.
    let events: Vec<SessionEvent> = (0..40)
        .map(|n| {
            let ts = workspace_core::time::parse_ts("2026-12-09T01:00:00Z").unwrap() + n * 60_000;
            match n % 4 {
                0 => SessionEvent::new("prompt", ts, json!({"text": "간트 차트 막대 색을 바꿔줘"})),
                1 => SessionEvent::new("file_edit", ts, json!({"path": format!("src/view_{n}.rs")})),
                2 => SessionEvent::new(
                    "bash",
                    ts,
                    json!({"command": "cargo test", "test": {"status": "passed", "summary": "ok"}}),
                ),
                _ => SessionEvent::new("stop", ts, json!({"last_assistant_message": "바꿨습니다."})),
            }
        })
        .collect();
    ingest_tx(
        &mut tx,
        &cfg,
        "perf-session",
        IngestRequest {
            client_version: "perf".into(),
            events,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    println!(
        "inserted 20,000 items ({:.1} MB of text) in {:.1}s",
        bytes as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
    demo_data::seed_demo(&db, &cfg).await.unwrap();

    let app = build_app(AppState::new(cfg, db));
    let measure = |label: &'static str, path: String| {
        let app = app.clone();
        let auth = format!("Bearer {token}");
        async move {
            let mut best = f64::MAX;
            let mut size = 0;
            let mut info = String::new();
            for _ in 0..5 {
                let req = Request::builder()
                    .uri(&path)
                    .header("host", "perf")
                    .header("authorization", &auth)
                    .body(Body::empty())
                    .unwrap();
                let t0 = Instant::now();
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), StatusCode::OK, "{path}");
                let body = resp.into_body().collect().await.unwrap().to_bytes();
                best = best.min(t0.elapsed().as_secs_f64() * 1000.0);
                size = body.len();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
                info = v.get("total").map(|t| format!("total {t}")).unwrap_or_default();
            }
            println!("{label:<44} {best:>8.2} ms  {size:>9} bytes  {info}");
            best
        }
    };

    println!("\nbest of 5, in-process (no network), 20k items:");
    let journal = measure("journal day (session entry)", "/api/v1/journal/2026-12-09".into()).await;
    measure("journal day (today, sample data)", "/api/v1/journal/today".into()).await;
    measure("journal range (31 days)", "/api/v1/journal?from=2026-01-01&to=2026-01-31".into()).await;
    measure(
        "timeline (one week)",
        "/api/v1/timeline?from=2026-01-05T00:00:00Z&to=2026-01-12T00:00:00Z".into(),
    )
    .await;
    measure("gantt (all)", "/api/v1/gantt".into()).await;
    let s3 = measure("search 3 chars Korean (로그인)", format!("/api/v1/search?q={}", enc("로그인"))).await;
    measure("search identifier (handle_login)", "/api/v1/search?q=handle_login".into()).await;
    measure(
        "search rare phrase (간트 차트 막대)",
        format!("/api/v1/search?q={}", enc("간트 차트 막대")),
    )
    .await;
    let s2 = measure(
        "search 2 chars Korean, LIKE scan (회의)",
        format!("/api/v1/search?q={}", enc("회의")),
    )
    .await;
    measure(
        "search 2 chars + kind filter (버그, page)",
        format!("/api/v1/search?q={}&kind=page", enc("버그")),
    )
    .await;
    measure(
        "search mixed (auth.rs 버그 로그인)",
        format!("/api/v1/search?q={}", enc("auth.rs 버그 로그인")),
    )
    .await;
    measure("search no match (없는검색어)", format!("/api/v1/search?q={}", enc("없는검색어"))).await;
    measure("search empty q, recency", "/api/v1/search".into()).await;
    // Worst case of the LIKE path: a two-character term that occurs nowhere reads every row.
    let s2_miss = measure(
        "search 2 chars, no match, full scan (뷁뷁)",
        format!("/api/v1/search?q={}", enc("뷁뷁")),
    )
    .await;
    measure(
        "search 3 chars + date range (로그인, 1 week)",
        format!("/api/v1/search?q={}&from=2026-01-05&to=2026-01-11", enc("로그인")),
    )
    .await;
    measure("items list (pages, limit 500)", "/api/v1/items?kind=page&limit=500".into()).await;
    let lite = measure("items list lite (pages, up to 5000)", "/api/v1/items?kind=page&lite=true".into()).await;
    measure(
        "items by exact title (wiki link lookup)",
        format!("/api/v1/items?kind=page&lite=true&title={}", enc("없는 제목")),
    )
    .await;

    // Generous ceilings: this is a smoke alarm, not the target itself.
    assert!(journal < 500.0, "journal day took {journal} ms");
    assert!(
        s3 < 2000.0 && s2 < 5000.0 && s2_miss < 5000.0,
        "search took {s3} / {s2} / {s2_miss} ms"
    );
    assert!(lite < 2000.0, "lite list took {lite} ms");
}
