//! Integration tests: the whole application in-process against a temporary database.

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};
use tower::ServiceExt;
use workspace_core::time::{fmt_ts, now_ms};
use workspace_server::config::Config;
use workspace_server::db::Db;
use workspace_server::router::{AppState, build_app};
use workspace_server::{auth, demo_data, reindex};

const HOST: &str = "workspace.test:8787";
const USER: &str = "tester";
const PASSWORD: &str = "correct horse 배터리";

#[derive(Clone, Copy, PartialEq)]
enum Auth {
    None,
    Cookie,
    /// Cookie with an `Origin` of another site.
    CookieForeignOrigin,
    /// Cookie without `Origin` or `Referer`.
    CookieNoOrigin,
    Bearer,
}

struct TestApp {
    app: Router,
    state: AppState,
    cookie: String,
    token: String,
    _dir: tempfile::TempDir,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
    text: String,
}

fn password_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| auth::hash_password(PASSWORD).unwrap())
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl TestApp {
    async fn new() -> TestApp {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        let db = Db::open(&cfg.db_path()).await.unwrap();
        sqlx::query("INSERT INTO user (id, username, password_hash, updated_at) VALUES (1, ?1, ?2, '2026-01-01T00:00:00.000Z')")
            .bind(USER)
            .bind(password_hash())
            .execute(&db.w)
            .await
            .unwrap();
        let token = auth::create_token(&db, "test").await.unwrap();
        let state = AppState::new(cfg, db);
        let app = build_app(state.clone());
        let mut t = TestApp {
            app,
            state,
            cookie: String::new(),
            token,
            _dir: dir,
        };
        t.cookie = t.login().await;
        t
    }

    async fn login(&self) -> String {
        let r = self
            .send(
                Method::POST,
                "/api/v1/auth/login",
                Some(json!({"username": USER, "password": PASSWORD})),
                Auth::None,
                &[],
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let set_cookie = r.headers.get("set-cookie").unwrap().to_str().unwrap().to_string();
        set_cookie.split(';').next().unwrap().to_string()
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>, auth: Auth, extra: &[(&str, &str)]) -> Reply {
        let mut req = Request::builder().method(method).uri(path).header("host", HOST);
        match auth {
            Auth::None => {}
            Auth::Cookie => req = req.header("cookie", &self.cookie).header("origin", format!("http://{HOST}")),
            Auth::CookieForeignOrigin => req = req.header("cookie", &self.cookie).header("origin", "https://evil.example"),
            Auth::CookieNoOrigin => req = req.header("cookie", &self.cookie),
            Auth::Bearer => req = req.header("authorization", format!("Bearer {}", self.token)),
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let req = match body {
            Some(v) => req
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Reply {
            status,
            headers,
            body,
            text,
        }
    }

    async fn get(&self, path: &str) -> Reply {
        self.send(Method::GET, path, None, Auth::Cookie, &[]).await
    }

    async fn post(&self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, Some(body), Auth::Cookie, &[]).await
    }

    async fn patch(&self, path: &str, body: Value) -> Reply {
        self.send(Method::PATCH, path, Some(body), Auth::Cookie, &[]).await
    }

    async fn create(&self, body: Value) -> Value {
        let r = self.post("/api/v1/items", body).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        r.body
    }

    async fn ingest(&self, session: &str, events: Value) -> Reply {
        self.send(
            Method::POST,
            &format!("/api/v1/ingest/claude-code/sessions/{session}/events"),
            Some(json!({"client_version": "test", "events": events})),
            Auth::Bearer,
            &[],
        )
        .await
    }

    async fn search(&self, query: &str) -> Reply {
        let r = self.get(&format!("/api/v1/search?{query}")).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        r
    }
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn titles(r: &Reply) -> Vec<String> {
    r.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["item"]["title"].as_str().unwrap().to_string())
        .collect()
}

/// A session on 2026-12-09 (Seoul), 10:00-10:20 local.
fn session_events() -> Value {
    json!([
        {"id": "01A", "ts": "2026-12-09T01:00:00Z", "kind": "session_start", "payload": {"source": "startup", "project": "shop-api", "git_root_name": "shop-api", "branch": "main", "head_sha": "abc1234", "model": "m"}},
        {"id": "01B", "ts": "2026-12-09T01:00:30Z", "kind": "prompt", "payload": {"text": "로그인 잠금 처리 추가해줘"}},
        {"id": "01C", "ts": "2026-12-09T01:02:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/auth.rs", "agent": false}},
        {"id": "01D", "ts": "2026-12-09T01:04:00Z", "kind": "bash", "payload": {"command": "cargo test auth", "description": null, "test": {"status": "passed", "summary": "12 passed"}}},
        {"id": "01E", "ts": "2026-12-09T01:10:00Z", "kind": "prompt", "payload": {"text": "커밋해줘"}},
        {"id": "01F", "ts": "2026-12-09T01:12:00Z", "kind": "stop", "payload": {"last_assistant_message": "handle_login 에 잠금 처리를 넣었습니다.", "git_status": [], "commits": [{"sha": "def5678", "subject": "feat: 로그인 잠금"}], "head_sha": "def5678"}},
        {"id": "01G", "ts": "2026-12-09T01:13:00Z", "kind": "narrative", "payload": {"summary": "로그인 5회 실패 시 잠금", "done": ["handle_login 수정"], "decisions": [{"choice": "메모리 카운터", "reason": "단일 서버"}], "tests_note": null, "remaining": ["해제 화면"], "tags": ["인증"]}}
    ])
}

// ---------------------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn auth_required_everywhere_except_login() {
    let t = TestApp::new().await;
    for (method, path) in [
        (Method::GET, "/api/v1/me"),
        (Method::GET, "/api/v1/items"),
        (Method::POST, "/api/v1/items"),
        (Method::GET, "/api/v1/journal/2026-12-09"),
        (Method::GET, "/api/v1/search?q=x"),
        (Method::POST, "/api/v1/auth/logout"),
        (Method::POST, "/api/v1/ingest/claude-code/sessions/s/events"),
        (Method::GET, "/api/v1/no/such/route"),
    ] {
        let r = t.send(method.clone(), path, None, Auth::None, &[]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(r.body["error"], "unauthorized");
    }
    // Garbage credentials are refused too.
    let r = t
        .send(
            Method::GET,
            "/api/v1/me",
            None,
            Auth::None,
            &[("authorization", "Bearer wt_wrong")],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = t
        .send(Method::GET, "/api/v1/me", None, Auth::None, &[("cookie", "worktrail_session=deadbeef")])
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // With a session, an unknown API route is a JSON 404.
    let r = t.get("/api/v1/no/such/route").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.body["error"], "not_found");
}

#[tokio::test]
async fn login_logout_and_me() {
    let t = TestApp::new().await;

    let bad = t
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({"username": USER, "password": "wrong"})),
            Auth::None,
            &[],
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(bad.body["error"], "invalid_credentials");
    let bad_user = t
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({"username": "nobody", "password": PASSWORD})),
            Auth::None,
            &[],
        )
        .await;
    assert_eq!(bad_user.status, StatusCode::UNAUTHORIZED);
    let malformed = t
        .send(Method::POST, "/api/v1/auth/login", Some(json!("just a string")), Auth::None, &[])
        .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.body["error"], "bad_request");

    let ok = t
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({"username": USER, "password": PASSWORD})),
            Auth::None,
            &[],
        )
        .await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(ok.body, json!({"username": USER}));
    let cookie = ok.headers.get("set-cookie").unwrap().to_str().unwrap();
    assert!(cookie.starts_with("worktrail_session="));
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax") && cookie.contains("Path=/"));
    assert!(!cookie.contains("Secure"), "Secure must be off unless WORKTRAIL_COOKIE_SECURE=true");

    let me = t.get("/api/v1/me").await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["username"], USER);
    assert_eq!(me.body["tz"], "Asia/Seoul");
    assert_eq!(me.body["day_boundary_hour"], 4);
    assert_eq!(me.body["today"].as_str().unwrap().len(), 10);

    // Bearer token works as well.
    let me = t.send(Method::GET, "/api/v1/me", None, Auth::Bearer, &[]).await;
    assert_eq!(me.status, StatusCode::OK);

    let out = t.send(Method::POST, "/api/v1/auth/logout", None, Auth::Cookie, &[]).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(out.headers.get("set-cookie").unwrap().to_str().unwrap().contains("Max-Age=0"));
    let after = t.get("/api/v1/me").await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cookie_mutations_need_a_matching_origin() {
    let t = TestApp::new().await;
    let body = json!({"kind": "page", "title": "출처 검사"});

    let foreign = t
        .send(Method::POST, "/api/v1/items", Some(body.clone()), Auth::CookieForeignOrigin, &[])
        .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(foreign.body["error"], "bad_origin");
    let missing = t
        .send(Method::POST, "/api/v1/items", Some(body.clone()), Auth::CookieNoOrigin, &[])
        .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);

    // Referer is accepted in place of Origin.
    let referer = t
        .send(
            Method::POST,
            "/api/v1/items",
            Some(body.clone()),
            Auth::CookieNoOrigin,
            &[("referer", "http://workspace.test:8787/pages")],
        )
        .await;
    assert_eq!(referer.status, StatusCode::CREATED);
    // Reads never need an Origin.
    let read = t.send(Method::GET, "/api/v1/items", None, Auth::CookieNoOrigin, &[]).await;
    assert_eq!(read.status, StatusCode::OK);
    // Bearer requests are exempt.
    let bearer = t.send(Method::POST, "/api/v1/items", Some(body.clone()), Auth::Bearer, &[]).await;
    assert_eq!(bearer.status, StatusCode::CREATED);
    // A login triggered from a foreign page is refused.
    let login = t
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({"username": USER, "password": PASSWORD})),
            Auth::None,
            &[("origin", "https://evil.example")],
        )
        .await;
    assert_eq!(login.status, StatusCode::FORBIDDEN);

    let list = t.get("/api/v1/items?kind=page").await;
    assert_eq!(list.body["items"].as_array().unwrap().len(), 2);
}

// ---------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------

/// 00:00 of today's calendar date in the test zone (Asia/Seoul), as the server writes it.
fn start_of_local_today() -> String {
    let tz = workspace_core::time::tz_or_utc("Asia/Seoul");
    let today = workspace_core::time::local_date_of(now_ms(), &tz, 0);
    fmt_ts(workspace_core::time::local_time_ms(&today, 0, 0, &tz).unwrap())
}

#[tokio::test]
async fn a_new_document_starts_today_and_nothing_else_does() {
    let t = TestApp::new().await;
    let want = start_of_local_today();

    let page = t.create(json!({"kind": "page", "title": "새 문서"})).await;
    assert_eq!(page["start_at"], want.as_str());
    assert_eq!(page["end_at"], Value::Null);
    assert_eq!(page["all_day"], true);
    // A start (or no start) the caller chose is kept.
    let chosen = t
        .create(json!({"kind": "page", "title": "정한 날", "start_at": "2026-03-01T15:00:00Z", "all_day": true}))
        .await;
    assert_eq!(chosen["start_at"], "2026-03-01T15:00:00.000Z");
    let none = t.create(json!({"kind": "page", "title": "기간 없음", "start_at": null})).await;
    assert_eq!(none["start_at"], Value::Null);
    // An end before today: no start after it.
    let ended = t
        .create(json!({"kind": "page", "title": "지난 일", "end_at": "2020-01-01T14:59:00Z"}))
        .await;
    assert_eq!(ended["start_at"], Value::Null);
    // Other kinds are as they were.
    let task = t.create(json!({"kind": "task", "title": "할 일"})).await;
    assert_eq!(task["start_at"], Value::Null);
    // A document that already exists keeps its (empty) period when it is changed.
    let id = id_of(&none);
    let changed = t.patch(&format!("/api/v1/items/{id}"), json!({"title": "기간 없음 2"})).await;
    assert_eq!(changed.body["start_at"], Value::Null);
}

#[tokio::test]
async fn item_crud_revisions_restore_and_soft_delete() {
    let t = TestApp::new().await;

    let item = t
        .create(json!({"kind": "page", "title": "  회의록 초안 ", "body_md": "첫 내용", "tags": ["#회의", "메모", "회의"], "props": {"색": "파랑"}}))
        .await;
    let id = id_of(&item);
    assert_eq!(id.len(), 26);
    assert_eq!(item["kind"], "page");
    assert_eq!(item["title"], "회의록 초안");
    assert_eq!(item["tags"], json!(["메모", "회의"]));
    assert_eq!(item["props"], json!({"색": "파랑"}));
    assert_eq!(item["source"], "manual");
    assert_eq!(item["facts"], Value::Null);
    assert_eq!(item["locked_fields"], json!([]));
    assert_eq!(item["deleted_at"], Value::Null);
    assert_eq!(item["created_at"], item["updated_at"]);
    // Every contract field is present.
    for key in [
        "id",
        "kind",
        "title",
        "body_md",
        "parent_id",
        "start_at",
        "end_at",
        "all_day",
        "local_date",
        "status",
        "progress",
        "project",
        "tags",
        "props",
        "facts",
        "pending_md",
        "source",
        "source_ref",
        "locked_fields",
        "sort_key",
        "created_at",
        "updated_at",
        "deleted_at",
    ] {
        assert!(item.get(key).is_some(), "missing {key}");
    }

    // Read back with links.
    let got = t.get(&format!("/api/v1/items/{id}")).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.body["item"]["id"], id.as_str());
    assert_eq!(got.body["links_out"], json!([]));
    assert_eq!(got.body["links_in"], json!([]));
    assert_eq!(
        t.get("/api/v1/items/01ZZZZZZZZZZZZZZZZZZZZZZZZ").await.status,
        StatusCode::NOT_FOUND
    );

    // Two edits -> two revisions holding the previous states, newest first.
    let v2 = t
        .patch(&format!("/api/v1/items/{id}"), json!({"title": "회의록", "body_md": "둘째 내용"}))
        .await;
    assert_eq!(v2.status, StatusCode::OK, "{}", v2.text);
    assert_eq!(v2.body["title"], "회의록");
    assert!(v2.body["updated_at"].as_str().unwrap() > item["updated_at"].as_str().unwrap());
    // Manual items never get locked fields.
    assert_eq!(v2.body["locked_fields"], json!([]));
    let v3 = t
        .patch(&format!("/api/v1/items/{id}"), json!({"body_md": "셋째 내용", "tags": ["회의"]}))
        .await;
    assert_eq!(v3.body["tags"], json!(["회의"]));

    // A PATCH that changes nothing writes no revision and keeps updated_at.
    let same = t.patch(&format!("/api/v1/items/{id}"), json!({"body_md": "셋째 내용"})).await;
    assert_eq!(same.body["updated_at"], v3.body["updated_at"]);

    let revs = t.get(&format!("/api/v1/items/{id}/revisions")).await;
    let revs = revs.body["revisions"].as_array().unwrap().clone();
    assert_eq!(revs.len(), 2);
    assert!(revs[0]["id"].as_i64().unwrap() > revs[1]["id"].as_i64().unwrap());
    assert_eq!(revs[0]["actor"], "user");
    assert_eq!(revs[0]["snapshot"]["body_md"], "둘째 내용");
    assert_eq!(revs[1]["snapshot"]["body_md"], "첫 내용");
    assert_eq!(revs[1]["snapshot"]["title"], "회의록 초안");
    assert_eq!(revs[1]["snapshot"]["tags"], json!(["메모", "회의"]));

    // Restore the oldest revision: content comes back and the restore itself is a revision.
    let restored = t
        .post(&format!("/api/v1/items/{id}/revisions/{}/restore", revs[1]["id"]), json!({}))
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    assert_eq!(restored.body["title"], "회의록 초안");
    assert_eq!(restored.body["body_md"], "첫 내용");
    assert_eq!(restored.body["tags"], json!(["메모", "회의"]));
    let revs = t.get(&format!("/api/v1/items/{id}/revisions")).await;
    assert_eq!(revs.body["revisions"].as_array().unwrap().len(), 3);
    assert_eq!(revs.body["revisions"][0]["snapshot"]["body_md"], "셋째 내용");
    assert_eq!(
        t.post(&format!("/api/v1/items/{id}/revisions/999999/restore"), json!({}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Soft delete: gone from lists, still readable, restorable.
    let del = t
        .send(Method::DELETE, &format!("/api/v1/items/{id}"), None, Auth::Cookie, &[])
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert_eq!(t.get("/api/v1/items?kind=page").await.body["items"], json!([]));
    let with_deleted = t.get("/api/v1/items?kind=page&include_deleted=true").await;
    assert_eq!(with_deleted.body["items"].as_array().unwrap().len(), 1);
    assert!(with_deleted.body["items"][0]["deleted_at"].is_string());
    assert!(t.get(&format!("/api/v1/items/{id}")).await.body["item"]["deleted_at"].is_string());
    assert_eq!(
        t.patch(&format!("/api/v1/items/{id}"), json!({"title": "x"})).await.status,
        StatusCode::NOT_FOUND
    );
    let back = t.post(&format!("/api/v1/items/{id}/restore"), json!({})).await;
    assert_eq!(back.status, StatusCode::OK);
    assert_eq!(back.body["deleted_at"], Value::Null);
    assert_eq!(t.get("/api/v1/items?kind=page").await.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        t.send(Method::DELETE, "/api/v1/items/01ZZZZZZZZZZZZZZZZZZZZZZZZ", None, Auth::Cookie, &[])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn list_filters_tree_and_ordering() {
    let t = TestApp::new().await;
    let root = t.create(json!({"kind": "page", "title": "뿌리", "sort_key": 2})).await;
    let other = t.create(json!({"kind": "page", "title": "다른 뿌리", "sort_key": 1})).await;
    let child = t
        .create(json!({"kind": "page", "title": "자식", "parent_id": id_of(&root), "tags": ["메모"]}))
        .await;
    let grandchild = t.create(json!({"kind": "page", "title": "손자", "parent_id": id_of(&child)})).await;
    t.create(json!({"kind": "task", "title": "할 일", "project": "workspace", "status": "doing"}))
        .await;

    let roots = t.get("/api/v1/items?kind=page&parent_id=root").await;
    let names: Vec<&str> = roots.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["다른 뿌리", "뿌리"], "ordered by sort_key");
    let children = t.get(&format!("/api/v1/items?parent_id={}", id_of(&root))).await;
    assert_eq!(children.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        t.get(&format!("/api/v1/items?tag={}", enc("메모"))).await.body["items"][0]["title"],
        "자식"
    );
    assert_eq!(
        t.get("/api/v1/items?project=workspace&status=doing").await.body["items"][0]["title"],
        "할 일"
    );
    assert_eq!(t.get("/api/v1/items?limit=2").await.body["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        t.get("/api/v1/items?limit=2&offset=4").await.body["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(t.get("/api/v1/items?kind=nope").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(t.get("/api/v1/items?limit=abc").await.status, StatusCode::BAD_REQUEST);
    // lite=true leaves out body_md and facts, nothing else.
    let lite = t.get("/api/v1/items?kind=task&lite=true").await;
    let item = &lite.body["items"][0];
    assert_eq!(item["title"], "할 일");
    assert!(item.get("body_md").is_none() && item.get("facts").is_none());
    assert_eq!(item.as_object().unwrap().len(), 23);

    // A page cannot be moved under its own descendant.
    let cycle = t
        .patch(&format!("/api/v1/items/{}", id_of(&root)), json!({"parent_id": id_of(&grandchild)}))
        .await;
    assert_eq!(cycle.status, StatusCode::CONFLICT);
    assert_eq!(cycle.body["error"], "cycle");
    let missing = t
        .patch(
            &format!("/api/v1/items/{}", id_of(&other)),
            json!({"parent_id": "01ZZZZZZZZZZZZZZZZZZZZZZZZ"}),
        )
        .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Deleting a page takes its subtree to the trash; restoring brings the subtree back.
    t.send(Method::DELETE, &format!("/api/v1/items/{}", id_of(&root)), None, Auth::Cookie, &[])
        .await;
    assert_eq!(t.get("/api/v1/items?kind=page").await.body["items"].as_array().unwrap().len(), 1);
    t.post(&format!("/api/v1/items/{}/restore", id_of(&root)), json!({})).await;
    assert_eq!(t.get("/api/v1/items?kind=page").await.body["items"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn validation_conflicts_and_defaults() {
    let t = TestApp::new().await;

    for bad in [
        json!({"title": "kind 없음"}),
        json!({"kind": "spaceship"}),
        json!({"kind": "task", "status": "live"}),
        json!({"kind": "task", "progress": 150}),
        json!({"kind": "block", "start_at": "내일"}),
        json!({"kind": "block", "start_at": "2026-12-09T03:00:00Z", "end_at": "2026-12-09T02:00:00Z"}),
        json!({"kind": "page", "tags": "문자열"}),
        json!({"kind": "page", "parent_id": "01ZZZZZZZZZZZZZZZZZZZZZZZZ"}),
    ] {
        let r = t.post("/api/v1/items", bad.clone()).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(r.body["error"], "validation");
        assert!(r.body["message"].is_string());
    }
    let not_json = t
        .send(
            Method::POST,
            "/api/v1/items",
            None,
            Auth::Cookie,
            &[("content-type", "application/json")],
        )
        .await;
    assert_eq!(not_json.status, StatusCode::BAD_REQUEST);

    // Defaults: tasks start as todo/0; local_date follows start_at in the owner's time zone
    // with the 04:00 day boundary (18:30Z = 03:30 next day in Seoul -> still Dec 9).
    let task = t.create(json!({"kind": "task", "title": "기본값"})).await;
    assert_eq!(task["status"], "todo");
    assert_eq!(task["progress"], 0);
    let block = t
        .create(json!({"kind": "block", "title": "밤 작업", "start_at": "2026-12-09T18:30:00Z", "end_at": "2026-12-09T19:30:00+00:00"}))
        .await;
    assert_eq!(block["local_date"], "2026-12-09");
    assert_eq!(block["start_at"], "2026-12-09T18:30:00.000Z");
    assert_eq!(block["end_at"], "2026-12-09T19:30:00.000Z");
    // Moving the block moves its journal day.
    let moved = t
        .patch(
            &format!("/api/v1/items/{}", id_of(&block)),
            json!({"start_at": "2026-12-09T19:00:00Z", "end_at": "2026-12-09T20:00:00Z"}),
        )
        .await;
    assert_eq!(moved.body["local_date"], "2026-12-10");
    // kind is immutable.
    assert_eq!(
        t.patch(&format!("/api/v1/items/{}", id_of(&block)), json!({"kind": "task"}))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // If-Match: a stale value is a conflict that carries the current item.
    let page = t.create(json!({"kind": "page", "title": "동시 수정"})).await;
    let path = format!("/api/v1/items/{}", id_of(&page));
    let stamp = page["updated_at"].as_str().unwrap().to_string();
    let first = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "첫 수정"})),
            Auth::Cookie,
            &[("if-match", &stamp)],
        )
        .await;
    assert_eq!(first.status, StatusCode::OK);
    let second = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "늦은 수정"})),
            Auth::Cookie,
            &[("if-match", &stamp)],
        )
        .await;
    assert_eq!(second.status, StatusCode::CONFLICT);
    assert_eq!(second.body["error"], "conflict");
    assert_eq!(second.body["current"]["title"], "첫 수정");
    let fresh = first.body["updated_at"].as_str().unwrap().to_string();
    let third = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "셋째"})),
            Auth::Cookie,
            &[("if-match", &fresh)],
        )
        .await;
    assert_eq!(third.status, StatusCode::OK);

    // One day note per date.
    let day = t
        .create(json!({"kind": "day", "local_date": "2026-12-09", "body_md": "오늘 메모"}))
        .await;
    let dup = t.post("/api/v1/items", json!({"kind": "day", "local_date": "2026-12-09"})).await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    assert_eq!(dup.body["current"]["id"], day["id"]);
}

#[tokio::test]
async fn links_follow_a_document_that_gets_a_new_title() {
    let t = TestApp::new().await;
    // Written before the document exists: this link is not recorded anywhere.
    let early = t.create(json!({"kind": "page", "title": "먼저 쓴 문서", "body_md": "나중에 생길 [[설계 메모]]"})).await;
    let target = t.create(json!({"kind": "page", "title": "설계 메모"})).await;
    let src = t
        .create(json!({"kind": "page", "title": "색인", "body_md": "참고: [[설계 메모]], [[설계 메모#요약|요약]], `[[설계 메모]]`, [[다른 문서]]"}))
        .await;
    let renamed = t.patch(&format!("/api/v1/items/{}", id_of(&target)), json!({"title": "설계안"})).await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);

    let got = t.get(&format!("/api/v1/items/{}", id_of(&src))).await;
    assert_eq!(got.body["item"]["body_md"], "참고: [[설계안]], [[설계안#요약|요약]], `[[설계 메모]]`, [[다른 문서]]");
    assert_eq!(got.body["links_out"], json!([{"src": id_of(&src), "dst": id_of(&target), "rel": "mentions"}]));
    let got = t.get(&format!("/api/v1/items/{}", id_of(&early))).await;
    assert_eq!(got.body["item"]["body_md"], "나중에 생길 [[설계안]]");
    // The text before the change is kept in the history of the document that was rewritten.
    let revs = t.get(&format!("/api/v1/items/{}/revisions", id_of(&src))).await;
    assert_eq!(revs.status, StatusCode::OK, "{}", revs.text);

    // Two documents of one title: only the links that led to the renamed one follow.
    let twin = t.create(json!({"kind": "page", "title": "설계안"})).await;
    t.patch(&format!("/api/v1/items/{}", id_of(&twin)), json!({"title": "둘째 설계안"})).await;
    let got = t.get(&format!("/api/v1/items/{}", id_of(&src))).await;
    assert_eq!(got.body["item"]["body_md"], "참고: [[설계안]], [[설계안#요약|요약]], `[[설계 메모]]`, [[다른 문서]]");
}

#[tokio::test]
async fn wiki_links_become_mentions() {
    let t = TestApp::new().await;
    let target = t.create(json!({"kind": "page", "title": "설계 메모"})).await;
    let other = t.create(json!({"kind": "page", "title": "검색 메모"})).await;
    let src = t
        .create(json!({"kind": "page", "title": "색인", "body_md": "참고: [[설계 메모]] 와 [[없는 문서]]"}))
        .await;
    let got = t.get(&format!("/api/v1/items/{}", id_of(&src))).await;
    assert_eq!(
        got.body["links_out"],
        json!([{"src": id_of(&src), "dst": id_of(&target), "rel": "mentions"}])
    );
    let back = t.get(&format!("/api/v1/items/{}", id_of(&target))).await;
    assert_eq!(back.body["links_in"].as_array().unwrap().len(), 1);

    // Editing the body re-derives the links.
    t.patch(
        &format!("/api/v1/items/{}", id_of(&src)),
        json!({"body_md": format!("이제는 [[검색 메모|검색]] 과 [[{}]]", id_of(&target))}),
    )
    .await;
    let got = t.get(&format!("/api/v1/items/{}", id_of(&src))).await;
    let mut dsts: Vec<String> = got.body["links_out"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["dst"].as_str().unwrap().to_string())
        .collect();
    dsts.sort();
    let mut expected = vec![id_of(&target), id_of(&other)];
    expected.sort();
    assert_eq!(dsts, expected);
}

// ---------------------------------------------------------------------------------------
// Tags, projects, links
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn tags_rename_and_merge() {
    let t = TestApp::new().await;
    let a = t
        .create(json!({"kind": "page", "title": "문서 A", "tags": ["회의", "메모"], "project": "workspace"}))
        .await;
    let b = t
        .create(json!({"kind": "page", "title": "문서 B", "tags": ["미팅"], "project": "workspace"}))
        .await;
    let c = t
        .create(json!({"kind": "page", "title": "문서 C", "tags": ["미팅", "회의"], "project": "blog"}))
        .await;

    let tags = t.get("/api/v1/tags").await;
    let list = tags.body["tags"].as_array().unwrap().clone();
    let find = |list: &[Value], name: &str| list.iter().find(|x| x["name"] == name).cloned().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(find(&list, "회의")["count"], 2);
    assert_eq!(find(&list, "미팅")["count"], 2);
    assert_eq!(find(&list, "메모")["color"], Value::Null);

    // Plain rename + colour.
    let memo_id = find(&list, "메모")["id"].as_i64().unwrap();
    let renamed = t
        .patch(&format!("/api/v1/tags/{memo_id}"), json!({"name": "노트", "color": "#3366ff"}))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(renamed.body, json!({"id": memo_id, "name": "노트", "color": "#3366ff", "count": 1}));
    assert_eq!(
        t.get(&format!("/api/v1/items/{}", id_of(&a))).await.body["item"]["tags"],
        json!(["노트", "회의"])
    );
    // The renamed tag is searchable right away (search_extra is refreshed).
    assert_eq!(titles(&t.search(&format!("q={}", enc("노트"))).await), vec!["문서 A"]);

    // Rename onto an existing name merges the two tags.
    let meeting_id = find(&list, "미팅")["id"].as_i64().unwrap();
    let target_id = find(&list, "회의")["id"].as_i64().unwrap();
    let merged = t.patch(&format!("/api/v1/tags/{meeting_id}"), json!({"name": "회의"})).await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.text);
    assert_eq!(merged.body["id"], target_id);
    assert_eq!(merged.body["name"], "회의");
    assert_eq!(merged.body["count"], 3);
    let tags = t.get("/api/v1/tags").await;
    assert_eq!(tags.body["tags"].as_array().unwrap().len(), 2);
    assert_eq!(
        t.get(&format!("/api/v1/items/{}", id_of(&b))).await.body["item"]["tags"],
        json!(["회의"])
    );
    assert_eq!(
        t.get(&format!("/api/v1/items/{}", id_of(&c))).await.body["item"]["tags"],
        json!(["회의"])
    );
    assert_eq!(
        t.get(&format!("/api/v1/items?tag={}", enc("회의"))).await.body["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    assert_eq!(
        t.patch("/api/v1/tags/99999", json!({"name": "x"})).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        t.patch(&format!("/api/v1/tags/{target_id}"), json!({"name": "  "})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let projects = t.get("/api/v1/projects").await;
    let mut counts: Vec<(String, i64)> = projects.body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap().to_string(), p["count"].as_i64().unwrap()))
        .collect();
    counts.sort();
    assert_eq!(counts, vec![("blog".to_string(), 1), ("workspace".to_string(), 2)]);
}

#[tokio::test]
async fn links_and_dependency_cycles() {
    let t = TestApp::new().await;
    let a = id_of(&t.create(json!({"kind": "task", "title": "A"})).await);
    let b = id_of(&t.create(json!({"kind": "task", "title": "B"})).await);
    let c = id_of(&t.create(json!({"kind": "task", "title": "C"})).await);
    let page = id_of(&t.create(json!({"kind": "page", "title": "문서"})).await);
    let entry = id_of(&t.create(json!({"kind": "entry", "title": "작업 기록"})).await);
    let put = |src: &str, dst: &str, rel: &str| {
        t.send(
            Method::PUT,
            "/api/v1/links",
            Some(json!({"src": src, "dst": dst, "rel": rel})),
            Auth::Cookie,
            &[],
        )
    };

    // B depends on A, C depends on B.
    assert_eq!(put(&b, &a, "depends_on").await.status, StatusCode::NO_CONTENT);
    assert_eq!(put(&c, &b, "depends_on").await.status, StatusCode::NO_CONTENT);
    // Putting the same link twice is fine.
    assert_eq!(put(&c, &b, "depends_on").await.status, StatusCode::NO_CONTENT);
    // A depends on C would close the loop A -> C -> B -> A.
    let cycle = put(&a, &c, "depends_on").await;
    assert_eq!(cycle.status, StatusCode::CONFLICT);
    assert_eq!(cycle.body["error"], "cycle");
    assert_eq!(put(&a, &a, "depends_on").await.body["error"], "cycle");
    assert_eq!(put(&a, &b, "depends_on").await.body["error"], "cycle");

    assert_eq!(put(&a, &page, "depends_on").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(put(&page, &a, "logs").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(put(&a, &b, "friends").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        put(&a, "01ZZZZZZZZZZZZZZZZZZZZZZZZ", "depends_on").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(put(&entry, &a, "logs").await.status, StatusCode::NO_CONTENT);

    let got = t.get(&format!("/api/v1/items/{b}")).await;
    assert_eq!(got.body["links_out"], json!([{"src": b, "dst": a, "rel": "depends_on"}]));
    assert_eq!(got.body["links_in"], json!([{"src": c, "dst": b, "rel": "depends_on"}]));

    // After removing C -> B the reverse direction is allowed.
    let del = t
        .send(
            Method::DELETE,
            &format!("/api/v1/links?src={c}&dst={b}&rel=depends_on"),
            None,
            Auth::Cookie,
            &[],
        )
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert_eq!(put(&a, &c, "depends_on").await.status, StatusCode::NO_CONTENT);
    assert_eq!(
        t.send(Method::DELETE, "/api/v1/links?src=x", None, Auth::Cookie, &[]).await.status,
        StatusCode::BAD_REQUEST
    );
}

// ---------------------------------------------------------------------------------------
// Ingest
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn ingest_is_idempotent_and_folds_an_entry() {
    let t = TestApp::new().await;

    // Cookie sessions may not ingest without an Origin; the hook uses a bearer token.
    let first = t.ingest("sess-1", session_events()).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    assert_eq!(first.body["accepted"], 7);
    assert_eq!(first.body["duplicates"], 0);
    let ids = first.body["entry_ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 1);
    let id = ids[0].as_str().unwrap().to_string();

    let entry = t.get(&format!("/api/v1/items/{id}")).await.body["item"].clone();
    assert_eq!(entry["kind"], "entry");
    assert_eq!(entry["source"], "claude_code");
    assert_eq!(entry["source_ref"], "sess-1#2026-12-09");
    assert_eq!(entry["local_date"], "2026-12-09");
    assert_eq!(entry["title"], "로그인 5회 실패 시 잠금");
    assert_eq!(entry["status"], "live");
    assert_eq!(entry["project"], "shop-api");
    assert_eq!(entry["tags"], json!(["인증"]));
    assert_eq!(entry["start_at"], "2026-12-09T01:00:00.000Z");
    assert_eq!(entry["end_at"], "2026-12-09T01:13:00.000Z");
    let body = entry["body_md"].as_str().unwrap();
    for heading in ["## 요약", "## 한 일", "## 최종 선택과 이유", "## 테스트", "## 남은 일"] {
        assert!(body.contains(heading), "{heading} missing in {body}");
    }
    let facts = &entry["facts"];
    assert_eq!(facts["session_id"], "sess-1");
    assert_eq!(facts["has_narrative"], true);
    assert_eq!(
        facts["active_spans"],
        json!([
            ["2026-12-09T01:00:00.000Z", "2026-12-09T01:04:00.000Z"],
            ["2026-12-09T01:10:00.000Z", "2026-12-09T01:13:00.000Z"]
        ])
    );
    assert_eq!(facts["active_minutes"], 7);
    assert_eq!(facts["files"], json!([{"path": "src/auth.rs", "edits": 1, "via": "tool"}]));
    assert_eq!(facts["tests"][0]["status"], "passed");
    assert_eq!(facts["git"]["commits"], json!([{"sha": "def5678", "subject": "feat: 로그인 잠금"}]));
    assert_eq!(facts["git"]["start_sha"], "abc1234");
    assert_eq!(facts["git"]["end_sha"], "def5678");

    // The same batch again: nothing accepted, same entry, nothing rewritten.
    let again = t.ingest("sess-1", session_events()).await;
    assert_eq!(again.body["accepted"], 0);
    assert_eq!(again.body["duplicates"], 7);
    assert_eq!(again.body["entry_ids"], json!([id]));
    let after = t.get(&format!("/api/v1/items/{id}")).await.body["item"].clone();
    assert_eq!(after["updated_at"], entry["updated_at"]);
    assert_eq!(t.get("/api/v1/items?kind=entry").await.body["items"].as_array().unwrap().len(), 1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_event")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(count, 7);

    // A later batch (overlapping the first) updates the same entry.
    let more = t
        .ingest(
            "sess-1",
            json!([
                {"id": "01G", "ts": "2026-12-09T01:13:00Z", "kind": "narrative", "payload": {"summary": "중복"}},
                {"id": "01H", "ts": "2026-12-09T01:20:00Z", "kind": "session_end", "payload": {"reason": "logout"}}
            ]),
        )
        .await;
    assert_eq!(more.body["accepted"], 1);
    assert_eq!(more.body["duplicates"], 1);
    assert_eq!(more.body["entry_ids"], json!([id]));
    let ended = t.get(&format!("/api/v1/items/{id}")).await.body["item"].clone();
    assert_eq!(ended["status"], "final");
    assert_eq!(ended["facts"]["end_reason"], "logout");
    assert_eq!(ended["title"], "로그인 5회 실패 시 잠금");

    // Ingest needs authentication.
    let anon = t
        .send(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/sess-1/events",
            Some(json!({"events": []})),
            Auth::None,
            &[],
        )
        .await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ingest_tolerates_unknown_kinds_and_broken_events() {
    let t = TestApp::new().await;
    let r = t
        .ingest(
            "sess-odd",
            json!([
                {"id": "A1", "ts": "2026-12-09T01:00:00Z", "kind": "prompt", "payload": {"text": "첫 프롬프트"}},
                {"id": "A2", "ts": "2026-12-09T01:00:10Z", "kind": "brand_new_kind", "payload": {"x": [1, 2, {"y": null}]}},
                {"id": "A3", "ts": "2026-12-09T01:00:20Z", "kind": "bash"},
                {"id": "A4", "ts": "not a timestamp", "kind": "prompt", "payload": {"text": 42}},
                {"id": "A5", "ts": "2026-12-09T01:00:30Z", "kind": "stop", "payload": {"commits": "nope", "git_status": null}},
                {"ts": "2026-12-09T01:00:40Z", "kind": "prompt", "payload": {"text": "id 없음"}},
                {"id": "A7", "ts": "2026-12-09T01:00:50Z", "payload": {"text": "kind 없음"}},
                {"id": "A8", "ts": "2026-12-09T01:01:00Z", "kind": "file_edit", "payload": "문자열 페이로드"}
            ]),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // Events without id or kind are skipped; everything else is stored.
    assert_eq!(r.body["accepted"], 6);
    let stored: Vec<String> = sqlx::query_scalar("SELECT kind FROM session_event WHERE session_id = 'sess-odd' ORDER BY id")
        .fetch_all(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(stored, vec!["prompt", "brand_new_kind", "bash", "prompt", "stop", "file_edit"]);
    assert!(!r.body["entry_ids"].as_array().unwrap().is_empty());

    // Missing fields at the top level are fine too.
    let empty = t
        .send(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/sess-empty/events",
            Some(json!({})),
            Auth::Bearer,
            &[],
        )
        .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.body, json!({"accepted": 0, "duplicates": 0, "entry_ids": []}));
}

#[tokio::test]
async fn ingest_redacts_secrets_again_on_the_server() {
    let t = TestApp::new().await;
    let r = t
        .ingest(
            "sess-secret",
            json!([
                {"id": "S1", "ts": "2026-12-09T01:00:00Z", "kind": "prompt", "payload": {"text": "키는 sk-ant-api03-AbCdEfGhIjKlMnOpQrSt 이고 password=hunter2 야"}},
                {"id": "S2", "ts": "2026-12-09T01:00:10Z", "kind": "bash", "payload": {"command": "cat .env.production", "description": "환경 파일 확인"}},
                {"id": "S3", "ts": "2026-12-09T01:00:20Z", "kind": "bash", "payload": {"command": "curl -H 'Authorization: Bearer abcdef1234567890' https://api.example.com"}}
            ]),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let payloads: Vec<String> = sqlx::query_scalar("SELECT payload FROM session_event WHERE session_id = 'sess-secret'")
        .fetch_all(&t.state.db.r)
        .await
        .unwrap();
    let all = payloads.join("\n");
    assert!(
        !all.contains("AbCdEfGhIjKlMnOpQrSt")
            && !all.contains("hunter2")
            && !all.contains("abcdef1234567890")
            && !all.contains(".env.production"),
        "{all}"
    );
    let id = r.body["entry_ids"][0].as_str().unwrap();
    let entry = t.get(&format!("/api/v1/items/{id}")).await;
    let text = entry.text;
    assert!(!text.contains("hunter2") && !text.contains("AbCdEfGhIjKlMnOpQrSt"));
    assert!(text.contains("[REDACTED]"));
}

#[tokio::test]
async fn locked_fields_pending_md_and_merge() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    let auto_body = t.get(&path).await.body["item"]["body_md"].as_str().unwrap().to_string();

    // The owner rewrites title and body: both become locked.
    let edited = t
        .patch(&path, json!({"title": "내가 고친 제목", "body_md": "내가 직접 쓴 본문"}))
        .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text);
    assert_eq!(edited.body["locked_fields"], json!(["title", "body_md"]));
    assert_eq!(edited.body["pending_md"], Value::Null);
    // The revision keeps what the hook had written.
    let revs = t.get(&format!("{path}/revisions")).await;
    assert_eq!(revs.body["revisions"][0]["actor"], "user");
    assert_eq!(revs.body["revisions"][0]["snapshot"]["body_md"], auto_body.as_str());

    // New activity with a new narrative arrives.
    let more = t
        .ingest(
            "sess-1",
            json!([
                {"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/lock.rs", "agent": false}},
                {"id": "02B", "ts": "2026-12-09T01:16:00Z", "kind": "narrative", "payload": {"summary": "잠금 해제 API까지 완성", "done": ["잠금 해제 API"], "tags": ["api"]}}
            ]),
        )
        .await;
    assert_eq!(more.body["accepted"], 2);
    let item = t.get(&path).await.body["item"].clone();
    // Locked fields are untouched...
    assert_eq!(item["title"], "내가 고친 제목");
    assert_eq!(item["body_md"], "내가 직접 쓴 본문");
    // ...unlocked ones follow the fold, tags are only added to...
    assert_eq!(item["end_at"], "2026-12-09T01:16:00.000Z");
    assert_eq!(item["tags"], json!(["api", "인증"]));
    assert_eq!(item["facts"]["files"].as_array().unwrap().len(), 2);
    // ...and the new narrative waits in pending_md.
    let pending = item["pending_md"].as_str().unwrap().to_string();
    assert!(pending.contains("잠금 해제 API까지 완성") && pending.contains("## 한 일"));

    // Re-sending the same batch does not disturb anything.
    let stamp = item["updated_at"].clone();
    t.ingest(
        "sess-1",
        json!([{"id": "02B", "ts": "2026-12-09T01:16:00Z", "kind": "narrative", "payload": {}}]),
    )
    .await;
    assert_eq!(t.get(&path).await.body["item"]["updated_at"], stamp);

    // Merge: pending text is appended under a separator and cleared.
    let merged = t.post(&format!("{path}/merge-pending"), json!({})).await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.text);
    assert_eq!(merged.body["pending_md"], Value::Null);
    assert_eq!(merged.body["body_md"], format!("내가 직접 쓴 본문\n\n---\n\n{pending}"));
    // Merging again is a no-op.
    let noop = t.post(&format!("{path}/merge-pending"), json!({})).await;
    assert_eq!(noop.body["updated_at"], merged.body["updated_at"]);

    // The owner locks the tags by editing them; the fold no longer adds to them.
    let tags = t.patch(&path, json!({"tags": ["내태그"]})).await;
    assert_eq!(tags.body["locked_fields"], json!(["title", "body_md", "tags"]));
    t.ingest(
        "sess-1",
        json!([{"id": "02C", "ts": "2026-12-09T01:17:00Z", "kind": "narrative", "payload": {"summary": "또 갱신", "tags": ["새태그"]}}]),
    )
    .await;
    let item = t.get(&path).await.body["item"].clone();
    assert_eq!(item["tags"], json!(["내태그"]));
    assert!(item["pending_md"].as_str().unwrap().contains("또 갱신"));

    // Unlocking the title hands it back to the fold on the next ingest.
    let unlocked = t.patch(&path, json!({"locked_fields": ["body_md", "tags"]})).await;
    assert_eq!(unlocked.body["locked_fields"], json!(["body_md", "tags"]));
    t.ingest(
        "sess-1",
        json!([{"id": "02D", "ts": "2026-12-09T01:18:00Z", "kind": "prompt", "payload": {"text": "끝"}}]),
    )
    .await;
    assert_eq!(t.get(&path).await.body["item"]["title"], "또 갱신");
}

#[tokio::test]
async fn session_across_the_day_boundary_gets_linked_entries() {
    let t = TestApp::new().await;
    // 03:50 and 04:10 Seoul time on Dec 10.
    let r = t
        .ingest(
            "night",
            json!([
                {"id": "N1", "ts": "2026-12-09T18:50:00Z", "kind": "prompt", "payload": {"text": "밤샘 작업"}},
                {"id": "N2", "ts": "2026-12-09T18:51:00Z", "kind": "bash", "payload": {"command": "make"}},
                {"id": "N3", "ts": "2026-12-09T19:10:00Z", "kind": "prompt", "payload": {"text": "4시 이후"}},
                {"id": "N4", "ts": "2026-12-09T19:11:00Z", "kind": "file_edit", "payload": {"path": "a.rs"}}
            ]),
        )
        .await;
    let ids = r.body["entry_ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2);
    let later = t.get(&format!("/api/v1/items/{}", ids[1].as_str().unwrap())).await;
    assert_eq!(later.body["item"]["local_date"], "2026-12-10");
    assert_eq!(later.body["links_out"], json!([{"src": ids[1], "dst": ids[0], "rel": "continues"}]));
}

// ---------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn journal_view_shapes() {
    let t = TestApp::new().await;
    t.ingest("sess-1", session_events()).await;
    t.ingest(
        "sess-0",
        json!([{"id": "Z1", "ts": "2026-12-07T02:00:00Z", "kind": "prompt", "payload": {"text": "이틀 전 질문"}}]),
    )
    .await;
    t.ingest(
        "sess-2",
        json!([
            {"id": "Y1", "ts": "2026-12-11T02:00:00Z", "kind": "session_start", "payload": {"project": "blog"}},
            {"id": "Y2", "ts": "2026-12-11T02:00:10Z", "kind": "prompt", "payload": {"text": "이틀 뒤 작업"}},
            {"id": "Y3", "ts": "2026-12-11T02:01:00Z", "kind": "file_edit", "payload": {"path": "post.md"}}
        ]),
    )
    .await;
    let manual = t.create(json!({"kind": "entry", "title": "오전 회의", "start_at": "2026-12-08T23:30:00Z", "end_at": "2026-12-09T00:30:00Z", "project": "workspace"})).await;
    assert_eq!(manual["local_date"], "2026-12-09");
    let day = t
        .create(json!({"kind": "day", "local_date": "2026-12-09", "body_md": "오늘의 메모"}))
        .await;

    let j = t.get("/api/v1/journal/2026-12-09").await;
    assert_eq!(j.status, StatusCode::OK, "{}", j.text);
    assert_eq!(j.body["date"], "2026-12-09");
    assert_eq!(j.body["day"]["id"], day["id"]);
    let entries = j.body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    // Ordered by start time: the 08:30 meeting before the 10:00 session.
    assert_eq!(entries[0]["title"], "오전 회의");
    assert_eq!(entries[1]["title"], "로그인 5회 실패 시 잠금");
    assert!(entries[1]["facts"].is_object());
    assert_eq!(j.body["prev_date"], "2026-12-07");
    assert_eq!(j.body["next_date"], "2026-12-11");

    // The trivial entry of Dec 7 is included (the UI hides it).
    let j7 = t.get("/api/v1/journal/2026-12-07").await;
    assert_eq!(j7.body["entries"][0]["status"], "trivial");
    assert_eq!(j7.body["day"], Value::Null);
    assert_eq!(j7.body["prev_date"], Value::Null);
    assert_eq!(j7.body["next_date"], "2026-12-09");

    // A day without entries still answers, with neighbours.
    let j8 = t.get("/api/v1/journal/2026-12-08").await;
    assert_eq!(j8.body["entries"], json!([]));
    assert_eq!(j8.body["prev_date"], "2026-12-07");
    assert_eq!(j8.body["next_date"], "2026-12-09");
    assert_eq!(t.get("/api/v1/journal/today").await.status, StatusCode::OK);
    assert_eq!(t.get("/api/v1/journal/12-09").await.status, StatusCode::BAD_REQUEST);

    let range = t.get("/api/v1/journal?from=2026-12-01&to=2026-12-31").await;
    assert_eq!(range.status, StatusCode::OK, "{}", range.text);
    assert_eq!(
        range.body["days"],
        json!([
            {"date": "2026-12-07", "entry_count": 1, "active_minutes": 1, "projects": [], "trivial_count": 1},
            {"date": "2026-12-09", "entry_count": 2, "active_minutes": 67, "projects": ["shop-api", "workspace"], "trivial_count": 0},
            {"date": "2026-12-11", "entry_count": 1, "active_minutes": 1, "projects": ["blog"], "trivial_count": 0}
        ])
    );
    assert_eq!(t.get("/api/v1/journal?from=2026-12-08&to=2026-12-08").await.body["days"], json!([]));
    assert_eq!(t.get("/api/v1/journal?from=x").await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn timeline_view_shapes() {
    let t = TestApp::new().await;
    let ing = t.ingest("sess-1", session_events()).await;
    let entry_id = ing.body["entry_ids"][0].as_str().unwrap().to_string();
    let task = t.create(json!({"kind": "task", "title": "태스크는 타임테이블에 없다", "start_at": "2026-12-09T00:00:00Z", "end_at": "2026-12-09T09:00:00Z"})).await;
    let block = t
        .create(json!({"kind": "block", "title": "집중 시간", "start_at": "2026-12-09T00:30:00Z", "end_at": "2026-12-09T02:00:00Z", "parent_id": id_of(&task), "project": "workspace", "tags": ["계획"]}))
        .await;
    let manual = t
        .create(json!({"kind": "entry", "title": "수동 기록", "start_at": "2026-12-09T05:00:00Z", "end_at": "2026-12-09T05:45:00Z"}))
        .await;
    t.create(json!({"kind": "block", "title": "다음 날 블록", "start_at": "2026-12-10T01:00:00Z", "end_at": "2026-12-10T02:00:00Z"}))
        .await;

    let tl = t.get("/api/v1/timeline?from=2026-12-08T19:00:00Z&to=2026-12-09T19:00:00Z").await;
    assert_eq!(tl.status, StatusCode::OK, "{}", tl.text);
    let events = tl.body["events"].as_array().unwrap();
    assert_eq!(events.len(), 4, "{}", tl.text);
    assert_eq!(
        events[0],
        json!({
            "event_id": id_of(&block), "item_id": id_of(&block), "kind": "block", "title": "집중 시간",
            "start": "2026-12-09T00:30:00.000Z", "end": "2026-12-09T02:00:00.000Z", "actual": false, "editable": true,
            "project": "workspace", "tags": ["계획"], "status": null, "work_state": null, "parent_id": id_of(&task)
        })
    );
    // One box per active span of the session entry.
    assert_eq!(events[1]["event_id"], format!("{entry_id}#0"));
    assert_eq!(events[1]["item_id"], entry_id.as_str());
    assert_eq!(events[1]["kind"], "entry");
    assert_eq!(events[1]["actual"], true);
    assert_eq!(events[1]["editable"], false);
    assert_eq!(events[1]["start"], "2026-12-09T01:00:00.000Z");
    assert_eq!(events[1]["end"], "2026-12-09T01:04:00.000Z");
    assert_eq!(events[2]["event_id"], format!("{entry_id}#1"));
    assert_eq!(events[2]["tags"], json!(["인증"]));
    // A hand-written entry has no facts: one editable box from start_at to end_at.
    assert_eq!(events[3]["event_id"], id_of(&manual));
    assert_eq!(events[3]["actual"], false);
    assert_eq!(events[3]["editable"], true);

    // A window that only touches the second span.
    let narrow = t
        .get(&format!(
            "/api/v1/timeline?from={}&to={}",
            enc("2026-12-09T10:09:00+09:00"),
            enc("2026-12-09T10:11:00+09:00")
        ))
        .await;
    let events = narrow.body["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["kind"], "block");
    assert_eq!(events[1]["event_id"], format!("{entry_id}#1"));

    assert_eq!(
        t.get("/api/v1/timeline?from=2026-12-09T00:00:00Z").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        t.get("/api/v1/timeline?from=2026-12-09T00:00:00Z&to=2026-12-08T00:00:00Z")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn gantt_view_shapes() {
    let t = TestApp::new().await;
    let parent = t.create(json!({"kind": "task", "title": "상위", "project": "shop-api", "sort_key": 1, "start_at": "2026-12-08T00:00:00Z", "end_at": "2026-12-12T09:00:00Z"})).await;
    let a = t.create(json!({"kind": "task", "title": "로그인 잠금", "project": "shop-api", "parent_id": id_of(&parent), "sort_key": 2, "status": "doing", "progress": 40, "tags": ["인증"]})).await;
    let b = t
        .create(json!({"kind": "task", "title": "해제 화면", "project": "shop-api", "parent_id": id_of(&parent), "sort_key": 3}))
        .await;
    let other = t.create(json!({"kind": "task", "title": "다른 프로젝트", "project": "blog"})).await;
    let put = |src: String, dst: String, rel: &'static str| {
        t.send(
            Method::PUT,
            "/api/v1/links",
            Some(json!({"src": src, "dst": dst, "rel": rel})),
            Auth::Cookie,
            &[],
        )
    };
    assert_eq!(put(id_of(&b), id_of(&a), "depends_on").await.status, StatusCode::NO_CONTENT);
    assert_eq!(put(id_of(&other), id_of(&a), "depends_on").await.status, StatusCode::NO_CONTENT);

    let ing = t.ingest("sess-1", session_events()).await;
    let entry_id = ing.body["entry_ids"][0].as_str().unwrap().to_string();
    assert_eq!(put(entry_id.clone(), id_of(&a), "logs").await.status, StatusCode::NO_CONTENT);
    let manual = t
        .create(json!({"kind": "entry", "title": "수동 30분", "start_at": "2026-12-09T05:00:00Z", "end_at": "2026-12-09T05:30:00Z"}))
        .await;
    assert_eq!(put(id_of(&manual), id_of(&a), "logs").await.status, StatusCode::NO_CONTENT);

    let g = t.get("/api/v1/gantt?project=shop-api").await;
    assert_eq!(g.status, StatusCode::OK, "{}", g.text);
    let tasks = g.body["tasks"].as_array().unwrap();
    assert_eq!(
        tasks.iter().map(|x| x["title"].as_str().unwrap()).collect::<Vec<_>>(),
        vec!["상위", "로그인 잠금", "해제 화면"]
    );
    assert_eq!(
        tasks[1],
        json!({
            "id": id_of(&a), "kind": "task", "code": null, "title": "로그인 잠금", "parent_id": id_of(&parent), "start_at": null, "end_at": null,
            "status": "doing", "progress": 40, "project": "shop-api", "tags": ["인증"], "sort_key": 2.0, "work_state": "doing",
            "actual_minutes": 37,
            "entries": [
                {"id": entry_id, "title": "로그인 5회 실패 시 잠금", "start_at": "2026-12-09T01:00:00.000Z", "end_at": "2026-12-09T01:13:00.000Z", "local_date": "2026-12-09", "active_minutes": 7},
                {"id": id_of(&manual), "title": "수동 30분", "start_at": "2026-12-09T05:00:00.000Z", "end_at": "2026-12-09T05:30:00.000Z", "local_date": "2026-12-09", "active_minutes": 30}
            ]
        })
    );
    assert_eq!(tasks[0]["actual_minutes"], 0);
    assert_eq!(tasks[0]["entries"], json!([]));
    // Only dependencies between the returned tasks.
    assert_eq!(g.body["links"], json!([{"src": id_of(&b), "dst": id_of(&a), "rel": "depends_on"}]));

    let all = t.get("/api/v1/gantt").await;
    assert_eq!(all.body["tasks"].as_array().unwrap().len(), 4);
    assert_eq!(all.body["links"].as_array().unwrap().len(), 2);
    assert_eq!(t.get("/api/v1/gantt?project=none").await.body, json!({"tasks": [], "links": []}));
}

// ---------------------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------------------

async fn search_fixture(t: &TestApp) {
    t.create(json!({"kind": "page", "title": "주간 회의록", "body_md": "이번 주 회의에서 간트 차트 일정을 정했다.\n다음 회의는 금요일.", "tags": ["회의"], "project": "workspace"})).await;
    t.create(json!({"kind": "page", "title": "로그인 설계", "body_md": "handle_login 함수는 auth.rs 에 있고 Argon2 해시를 쓴다.", "tags": ["인증"], "project": "shop-api"})).await;
    t.create(
        json!({"kind": "task", "title": "간트차트 붙이기", "body_md": "SVAR Gantt 를 Svelte 화면에 붙인다. 버그 없이.", "project": "workspace"}),
    )
    .await;
    t.create(json!({"kind": "page", "title": "인용 메모", "body_md": "그는 \"빠른 검색\" 이 중요하다고 말했다. 100% 동의."}))
        .await;
    t.create(json!({"kind": "entry", "title": "버그 수정 기록", "body_md": "로그인 버그를 고쳤다. Handle_Login 의 분기 문제.", "start_at": "2026-12-05T01:00:00Z", "project": "shop-api"})).await;
    t.ingest("sess-1", session_events()).await;
}

#[tokio::test]
async fn search_korean_english_and_identifiers() {
    let t = TestApp::new().await;
    search_fixture(&t).await;

    // 3+ character Korean goes through the trigram index.
    let r = t.search(&format!("q={}", enc("회의록"))).await;
    assert_eq!(titles(&r), vec!["주간 회의록"]);
    assert_eq!(r.body["total"], 1);
    // body_md and facts are not part of search results.
    let item = &r.body["results"][0]["item"];
    assert!(item.get("body_md").is_none() && item.get("facts").is_none());
    assert!(item.get("id").is_some() && item.get("tags").is_some() && item.get("updated_at").is_some());

    // Two-syllable Korean (too short for trigram) is found by the LIKE scan.
    let r = t.search(&format!("q={}", enc("회의"))).await;
    assert_eq!(titles(&r), vec!["주간 회의록"]);
    let snippet = r.body["results"][0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("\u{1}회의\u{2}에서"), "{snippet:?}");
    let r = t.search(&format!("q={}", enc("버그"))).await;
    let mut found = titles(&r);
    found.sort();
    assert_eq!(found, vec!["간트차트 붙이기", "버그 수정 기록"]);
    assert_eq!(r.body["total"], 2);

    // A spaced short phrase is tried as one phrase first: "간트 차트" != "간트차트".
    assert_eq!(titles(&t.search(&format!("q={}", enc("간트 차트"))).await), vec!["주간 회의록"]);
    assert_eq!(titles(&t.search(&format!("q={}", enc("간트차트"))).await), vec!["간트차트 붙이기"]);

    // Identifiers with punctuation, case-insensitively.
    let r = t.search("q=auth.rs").await;
    let mut found = titles(&r);
    found.sort();
    assert_eq!(
        found,
        vec!["로그인 5회 실패 시 잠금", "로그인 설계"],
        "page body and the session's edited file path"
    );
    let r = t.search("q=handle_login").await;
    assert_eq!(r.body["total"], 3);
    let r = t.search("q=HANDLE_LOGIN").await;
    assert_eq!(r.body["total"], 3);
    let snippets: Vec<&str> = r.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["snippet"].as_str().unwrap())
        .collect();
    assert!(snippets.iter().any(|s| s.contains("\u{1}Handle_Login\u{2}")), "{snippets:?}");
    assert!(snippets.iter().any(|s| s.contains("\u{1}handle_login\u{2}")), "{snippets:?}");

    // Mixed Korean/English, not adjacent in the text: falls back to AND of terms,
    // with the short term as a LIKE filter.
    let r = t.search(&format!("q={}", enc("Argon2 로그인"))).await;
    assert_eq!(titles(&r), vec!["로그인 설계"]);
    let r = t.search(&format!("q={}", enc("handle_login 버그"))).await;
    assert_eq!(titles(&r), vec!["버그 수정 기록"]);
    let r = t.search(&format!("q={}", enc("svelte 간트"))).await;
    assert_eq!(titles(&r), vec!["간트차트 붙이기"]);

    // Tag names and commit subjects are searchable through search_extra.
    let r = t.search(&format!("q={}", enc("로그인 잠금"))).await;
    assert!(titles(&r).contains(&"로그인 5회 실패 시 잠금".to_string()));

    // No match.
    let r = t.search(&format!("q={}", enc("없는단어입니다"))).await;
    assert_eq!(r.body, json!({"results": [], "total": 0}));
}

#[tokio::test]
async fn search_survives_quotes_and_special_characters() {
    let t = TestApp::new().await;
    search_fixture(&t).await;

    // A query containing double quotes must not be a syntax error.
    let r = t.search(&format!("q={}", enc("\"빠른 검색\""))).await;
    assert_eq!(titles(&r), vec!["인용 메모"]);
    assert!(
        r.body["results"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("\u{1}\"빠른 검색\"\u{2}")
    );
    for q in [
        "\"",
        "\"\"\"",
        "a\"b",
        "AND OR NOT",
        "NEAR(",
        "*",
        "col:foo",
        "-x",
        "(((",
        "%",
        "_",
        "100%",
        "\\",
    ] {
        let r = t
            .send(Method::GET, &format!("/api/v1/search?q={}", enc(q)), None, Auth::Cookie, &[])
            .await;
        assert_eq!(r.status, StatusCode::OK, "query {q:?}: {}", r.text);
    }
    // LIKE wildcards are literal: "100%" matches only the text that has it; "_" alone nothing.
    assert_eq!(titles(&t.search(&format!("q={}", enc("100%"))).await), vec!["인용 메모"]);
    assert_eq!(
        t.search("q=_").await.body["total"],
        3,
        "only the three texts that contain handle_login have an underscore"
    );
    assert_eq!(
        t.search(&format!("q={}", enc("%"))).await.body["total"],
        1,
        "a literal percent sign, not a wildcard"
    );
}

#[tokio::test]
async fn search_filters_and_paging() {
    let t = TestApp::new().await;
    search_fixture(&t).await;

    // Empty q lists by recency.
    let all = t.search("").await;
    assert_eq!(all.body["total"], 6);
    assert_eq!(
        all.body["results"][0]["item"]["title"], "로그인 5회 실패 시 잠금",
        "most recently written first"
    );
    assert_eq!(t.search("limit=2").await.body["results"].as_array().unwrap().len(), 2);
    assert_eq!(t.search("limit=2&offset=4").await.body["results"].as_array().unwrap().len(), 2);
    assert_eq!(t.search("limit=2&offset=4").await.body["total"], 6);

    assert_eq!(t.search("kind=task").await.body["total"], 1);
    assert_eq!(t.search("kind=entry").await.body["total"], 2);
    assert_eq!(t.search("source=claude_code").await.body["total"], 1);
    assert_eq!(t.search("project=shop-api").await.body["total"], 3);
    assert_eq!(t.search(&format!("tag={}", enc("인증"))).await.body["total"], 2);
    assert_eq!(t.search("kind=entry&from=2026-12-09&to=2026-12-09").await.body["total"], 1);
    assert_eq!(t.search("kind=entry&to=2026-12-08").await.body["total"], 1);

    // Filters combine with text, for both the FTS and the LIKE path.
    assert_eq!(titles(&t.search("q=handle_login&kind=page").await), vec!["로그인 설계"]);
    assert_eq!(
        titles(&t.search(&format!("q={}&project=workspace", enc("버그"))).await),
        vec!["간트차트 붙이기"]
    );
    assert_eq!(
        t.search(&format!("q={}&kind=entry&source=manual", enc("로그인"))).await.body["total"],
        1
    );
    // Inline filters in the query text.
    assert_eq!(
        titles(&t.search(&format!("q={}", enc("handle_login kind:page"))).await),
        vec!["로그인 설계"]
    );
    assert_eq!(t.search(&format!("q={}", enc("tag:인증"))).await.body["total"], 2);

    // Deleted items are not found.
    let id = t.search("kind=task").await.body["results"][0]["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    t.send(Method::DELETE, &format!("/api/v1/items/{id}"), None, Auth::Cookie, &[])
        .await;
    assert_eq!(t.search(&format!("q={}", enc("간트차트"))).await.body["total"], 0);
    // Edits are searchable immediately (FTS triggers).
    let page_id = t.search(&format!("q={}", enc("회의록"))).await.body["results"][0]["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    t.patch(
        &format!("/api/v1/items/{page_id}"),
        json!({"body_md": "전혀 다른 내용: 타임테이블 점검"}),
    )
    .await;
    assert_eq!(t.search(&format!("q={}", enc("간트 차트"))).await.body["total"], 0);
    assert_eq!(t.search(&format!("q={}", enc("타임테이블"))).await.body["total"], 1);

    assert_eq!(t.get("/api/v1/search?kind=nope").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(t.get("/api/v1/search?from=12-09").await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn search_normalises_decomposed_hangul() {
    let t = TestApp::new().await;
    // Title typed as conjoining jamo (NFD, as macOS file names often are).
    let nfd_title = "\u{1112}\u{116c}\u{110b}\u{1174}\u{1105}\u{1169}\u{11a8}"; // 회의록
    let item = t.create(json!({"kind": "page", "title": nfd_title, "body_md": "본문"})).await;
    assert_eq!(item["title"], "회의록", "stored as NFC");
    assert_eq!(t.search(&format!("q={}", enc("회의록"))).await.body["total"], 1);
    assert_eq!(t.search(&format!("q={}", enc(nfd_title))).await.body["total"], 1);
    assert_eq!(
        t.search(&format!("q={}", enc("\u{1112}\u{116c}\u{110b}\u{1174}"))).await.body["total"],
        1
    );
}

// ---------------------------------------------------------------------------------------
// Static files, caching, compression
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn spa_fallback_and_api_404() {
    let t = TestApp::new().await;
    for path in [
        "/",
        "/login",
        "/journal/2026-12-09",
        "/pages/01ABC",
        "/timetable",
        "/gantt",
        "/search",
    ] {
        let r = t.send(Method::GET, path, None, Auth::None, &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert!(
            r.headers.get("content-type").unwrap().to_str().unwrap().starts_with("text/html"),
            "{path}"
        );
        assert_eq!(r.headers.get("cache-control").unwrap(), "no-cache");
        assert!(r.text.to_lowercase().contains("<!doctype html>"), "{path}");
    }
    // Outside /api/v1 an unknown API path is a JSON 404, never the SPA page.
    let r = t.send(Method::GET, "/api/v2/items", None, Auth::None, &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.body["error"], "not_found");
    let r = t.send(Method::POST, "/somewhere", None, Auth::None, &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn web_dir_serves_files_with_cache_headers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("index.html"), "<!doctype html><title>workspace test ui</title>").unwrap();
    std::fs::write(dir.path().join("assets/app-abc123.js"), "console.log('workspace');".repeat(200)).unwrap();
    std::fs::write(dir.path().join("secret.txt"), "top").unwrap();

    let data = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: data.path().to_path_buf(),
        web_dir: Some(dir.path().to_path_buf()),
        ..Config::default()
    };
    let db = Db::open(&cfg.db_path()).await.unwrap();
    let app = build_app(AppState::new(cfg, db));
    let call = |path: &'static str, headers: Vec<(&'static str, String)>| {
        let app = app.clone();
        async move {
            let mut req = Request::builder().uri(path).header("host", HOST);
            for (k, v) in headers {
                req = req.header(k, v);
            }
            let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let (parts, body) = resp.into_parts();
            (parts, body.collect().await.unwrap().to_bytes())
        }
    };

    let (index, body) = call("/", vec![]).await;
    assert_eq!(index.status, StatusCode::OK);
    assert_eq!(index.headers["cache-control"], "no-cache");
    assert!(String::from_utf8_lossy(&body).contains("workspace test ui"));
    // Client-side routes get index.html.
    let (route, body) = call("/journal/2026-12-09", vec![]).await;
    assert_eq!(route.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("workspace test ui"));

    let (asset, body) = call("/assets/app-abc123.js", vec![]).await;
    assert_eq!(asset.status, StatusCode::OK);
    assert_eq!(asset.headers["content-type"], "text/javascript; charset=utf-8");
    assert_eq!(asset.headers["cache-control"], "public, max-age=31536000, immutable");
    assert_eq!(body.len(), 5000);
    // Conditional request.
    let etag = asset.headers["etag"].to_str().unwrap().to_string();
    let (cached, body) = call("/assets/app-abc123.js", vec![("if-none-match", etag)]).await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());
    // Compression is negotiated.
    let (gz, body) = call("/assets/app-abc123.js", vec![("accept-encoding", "gzip".to_string())]).await;
    assert_eq!(gz.headers["content-encoding"], "gzip");
    assert!(body.len() < 1000);
    let (br, _) = call("/assets/app-abc123.js", vec![("accept-encoding", "br".to_string())]).await;
    assert_eq!(br.headers["content-encoding"], "br");

    // Missing assets are real 404s; path traversal is refused.
    let (missing, _) = call("/assets/old-hash.js", vec![]).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let (traversal, body) = call("/..%2Fsecret.txt", vec![]).await;
    assert!(!String::from_utf8_lossy(&body).contains("top") || traversal.status != StatusCode::OK);
    let (outside, body) = call("/%2E%2E/%2E%2E/etc/passwd", vec![]).await;
    assert!(outside.status == StatusCode::NOT_FOUND || String::from_utf8_lossy(&body).contains("workspace test ui"));
}

#[tokio::test]
async fn api_responses_support_etag_and_compression() {
    let t = TestApp::new().await;
    for i in 0..30 {
        t.create(json!({"kind": "page", "title": format!("문서 {i}"), "body_md": "같은 내용이 반복되는 본문 ".repeat(20)}))
            .await;
    }
    let first = t.get("/api/v1/items?kind=page").await;
    let etag = first.headers.get("etag").unwrap().to_str().unwrap().to_string();
    assert!(etag.starts_with("W/\""));
    assert_eq!(first.headers.get("cache-control").unwrap(), "private, no-cache");
    let second = t
        .send(
            Method::GET,
            "/api/v1/items?kind=page",
            None,
            Auth::Cookie,
            &[("if-none-match", &etag)],
        )
        .await;
    assert_eq!(second.status, StatusCode::NOT_MODIFIED);
    assert!(second.text.is_empty());
    // After a change the ETag no longer matches.
    t.create(json!({"kind": "page", "title": "새 문서"})).await;
    let third = t
        .send(
            Method::GET,
            "/api/v1/items?kind=page",
            None,
            Auth::Cookie,
            &[("if-none-match", &etag)],
        )
        .await;
    assert_eq!(third.status, StatusCode::OK);

    let gz = t
        .send(
            Method::GET,
            "/api/v1/items?kind=page",
            None,
            Auth::Cookie,
            &[("accept-encoding", "gzip, br")],
        )
        .await;
    assert_eq!(gz.status, StatusCode::OK);
    assert!(matches!(
        gz.headers.get("content-encoding").unwrap().to_str().unwrap(),
        "br" | "gzip"
    ));
}

// ---------------------------------------------------------------------------------------
// seed-demo, clear-demo, reindex
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn seed_demo_inserts_marked_data_and_clear_demo_removes_exactly_that() {
    let t = TestApp::new().await;
    let mine = t
        .create(json!({"kind": "page", "title": "내 진짜 문서", "tags": ["회의", "개인"]}))
        .await;
    let my_task = t.create(json!({"kind": "task", "title": "내 진짜 태스크"})).await;

    let report = demo_data::seed_demo(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(report.pages, 6);
    assert_eq!(report.tasks, 13);
    assert_eq!(report.blocks, 9);
    assert!(
        report.sessions >= 16,
        "today's sessions may be skipped right after the day boundary"
    );
    let today = t.get("/api/v1/me").await.body["today"].as_str().unwrap().to_string();
    assert_eq!(report.today, today);

    // Every sample item carries the tag.
    let tagged = t.get(&format!("/api/v1/items?tag={}&limit=1000", enc("샘플"))).await;
    let tagged = tagged.body["items"].as_array().unwrap().clone();
    let all = t.get("/api/v1/items?limit=1000").await.body["items"].as_array().unwrap().len();
    assert_eq!(tagged.len(), all - 2, "everything except my two items is tagged 샘플");
    let count = |kind: &str| tagged.iter().filter(|i| i["kind"] == kind).count();
    assert_eq!(count("page"), 6);
    assert_eq!(count("task"), 13);
    assert_eq!(count("block"), 9);
    assert_eq!(count("day"), 1);
    assert_eq!(count("entry"), report.entries);

    // Journal: seven days, 2-4 entries on each past day.
    let from = workspace_core::time::add_days(&today, -6).unwrap();
    let range = t.get(&format!("/api/v1/journal?from={from}&to={today}")).await;
    let days = range.body["days"].as_array().unwrap().clone();
    assert!(days.len() >= 6);
    for d in days.iter().filter(|d| d["date"] != today.as_str()) {
        let n = d["entry_count"].as_i64().unwrap();
        assert!((2..=4).contains(&n), "{d}");
        assert!(d["active_minutes"].as_i64().unwrap() > 0);
    }
    let entries: Vec<&Value> = tagged.iter().filter(|i| i["kind"] == "entry").collect();
    let auto: Vec<&&Value> = entries.iter().filter(|e| e["source"] == "claude_code").collect();
    assert_eq!(auto.len(), report.sessions);
    assert_eq!(auto.iter().filter(|e| e["status"] == "trivial").count(), 1);
    assert_eq!(
        auto.iter()
            .filter(|e| e["facts"]["has_narrative"] == false && e["status"] != "trivial")
            .count(),
        1
    );
    assert!(
        auto.iter()
            .any(|e| { e["facts"]["tests"].as_array().unwrap().iter().any(|x| x["status"] == "failed") })
    );
    assert!(
        auto.iter()
            .any(|e| { e["facts"]["commands"].as_array().unwrap().iter().any(|x| x["status"] == "failed") })
    );
    assert!(auto.iter().any(|e| !e["facts"]["git"]["commits"].as_array().unwrap().is_empty()));
    assert!(auto.iter().any(|e| e["facts"]["active_spans"].as_array().unwrap().len() >= 3));
    // Exactly one entry shows the "edited by hand, new narrative pending" state.
    let pending: Vec<&&&Value> = auto.iter().filter(|e| e["pending_md"].is_string()).collect();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["locked_fields"], json!(["body_md"]));
    assert!(pending[0]["body_md"].as_str().unwrap().contains("직접 덧붙인 메모"));

    // Pages form a tree with resolved [[links]].
    let roots = t.get("/api/v1/items?kind=page&parent_id=root").await;
    let root = roots.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["title"] == "workspace 시작하기 (샘플)")
        .unwrap()
        .clone();
    assert!(root["body_md"].as_str().unwrap().contains("```sh"));
    let detail = t.get(&format!("/api/v1/items/{}", id_of(&root))).await;
    assert_eq!(detail.body["links_out"].as_array().unwrap().len(), 2);
    assert_eq!(
        t.get(&format!("/api/v1/items?parent_id={}", id_of(&root))).await.body["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Gantt: two projects, hierarchy, dependencies, logged sessions.
    let g = t.get("/api/v1/gantt").await;
    let tasks = g.body["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 14);
    assert!(g.body["links"].as_array().unwrap().len() >= 8);
    assert!(tasks.iter().filter(|x| x["actual_minutes"].as_i64().unwrap() > 0).count() >= 8);
    assert_eq!(
        t.get("/api/v1/gantt?project=shop-api").await.body["tasks"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // Timetable around today: planned blocks and actual spans.
    let from = workspace_core::time::fmt_ts(workspace_core::time::now_ms() - 2 * 86_400_000);
    let to = workspace_core::time::fmt_ts(workspace_core::time::now_ms() + 3 * 86_400_000);
    let tl = t.get(&format!("/api/v1/timeline?from={from}&to={to}")).await;
    let events = tl.body["events"].as_array().unwrap();
    assert!(events.iter().filter(|e| e["kind"] == "block").count() >= 7);
    assert!(events.iter().any(|e| e["actual"] == true));

    // Search finds the Korean sample content.
    assert!(t.search(&format!("q={}", enc("회의"))).await.body["total"].as_i64().unwrap() >= 3);
    assert!(t.search(&format!("q={}", enc("간트 차트"))).await.body["total"].as_i64().unwrap() >= 1);
    assert!(t.search("q=auth.rs").await.body["total"].as_i64().unwrap() >= 2);

    // Seeding again replaces the sample data instead of doubling it.
    let again = demo_data::seed_demo(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(again.entries, report.entries);
    assert_eq!(t.get("/api/v1/items?limit=1000").await.body["items"].as_array().unwrap().len(), all);

    // reindex keeps everything in place (including the tag on entries without a narrative).
    let r = reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(r.sessions, report.sessions);
    assert_eq!(
        t.get(&format!("/api/v1/items?tag={}&limit=1000", enc("샘플"))).await.body["items"]
            .as_array()
            .unwrap()
            .len(),
        all - 2
    );
    assert!(t.search("q=auth.rs").await.body["total"].as_i64().unwrap() >= 2);

    // clear-demo removes the sample data and nothing else.
    let removed = demo_data::clear_demo(&t.state.db).await.unwrap();
    assert_eq!(removed.removed as usize, all - 2);
    assert_eq!(removed.moved_to_trash, 0);
    let left = t.get("/api/v1/items?limit=1000&include_deleted=true").await.body["items"]
        .as_array()
        .unwrap()
        .clone();
    let mut left_ids: Vec<String> = left.iter().map(id_of).collect();
    left_ids.sort();
    let mut mine_ids = vec![id_of(&mine), id_of(&my_task)];
    mine_ids.sort();
    assert_eq!(left_ids, mine_ids);
    let tags: Vec<String> = t.get("/api/v1/tags").await.body["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(tags, vec!["개인", "회의"], "my tags stay, sample-only tags are gone");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_event")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(events, 0);
    let (revs, links): (i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM item_rev), (SELECT COUNT(*) FROM link)")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!((revs, links), (0, 0));
}

#[tokio::test]
async fn reindex_refolds_sessions_and_rebuilds_the_index() {
    let t = TestApp::new().await;
    let ing = t.ingest("sess-1", session_events()).await;
    let id = ing.body["entry_ids"][0].as_str().unwrap().to_string();
    t.create(json!({"kind": "page", "title": "색인 대상", "body_md": "다시 만들 색인", "tags": ["색인"]}))
        .await;

    // Damage the derived data behind the server's back.
    sqlx::query("UPDATE item SET search_extra = '', active_minutes = 0")
        .execute(&t.state.db.w)
        .await
        .unwrap();
    sqlx::query("UPDATE item SET title = '망가진 제목' WHERE id = ?1")
        .bind(&id)
        .execute(&t.state.db.w)
        .await
        .unwrap();
    sqlx::query("INSERT INTO item_fts (item_fts) VALUES ('delete-all')")
        .execute(&t.state.db.w)
        .await
        .unwrap();
    assert_eq!(t.search("q=auth.rs").await.body["total"], 0);

    let r = reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(r.sessions, 1);
    assert_eq!(r.items, 2);
    let entry = t.get(&format!("/api/v1/items/{id}")).await.body["item"].clone();
    assert_eq!(entry["title"], "로그인 5회 실패 시 잠금");
    assert_eq!(t.search("q=auth.rs").await.body["total"], 1);
    assert_eq!(titles(&t.search(&format!("q={}", enc("색인"))).await), vec!["색인 대상"]);
    let range = t.get("/api/v1/journal?from=2026-12-09&to=2026-12-09").await;
    assert_eq!(range.body["days"][0]["active_minutes"], 7);
}

// ---------------------------------------------------------------------------------------
// Progress state (`work_state`) and the status board
// ---------------------------------------------------------------------------------------

fn ids(list: &Value) -> Vec<String> {
    list.as_array().unwrap().iter().map(id_of).collect()
}

#[tokio::test]
async fn a_tasks_work_state_is_its_status_both_ways() {
    let t = TestApp::new().await;
    // Created without either: todo.
    let task = t.create(json!({"kind": "task", "title": "칸반 붙이기"})).await;
    assert_eq!((&task["status"], &task["work_state"]), (&json!("todo"), &json!("todo")));
    assert_eq!(task["work_state_at"], task["created_at"]);
    let path = format!("/api/v1/items/{}", id_of(&task));

    // Either field sets both, and the change is stamped.
    let doing = t.patch(&path, json!({"work_state": "doing"})).await;
    assert_eq!(doing.status, StatusCode::OK, "{}", doing.text);
    assert_eq!(
        (&doing.body["status"], &doing.body["work_state"]),
        (&json!("doing"), &json!("doing"))
    );
    assert_eq!(doing.body["work_state_at"], doing.body["updated_at"]);
    let done = t.patch(&path, json!({"status": "done"})).await;
    assert_eq!((&done.body["status"], &done.body["work_state"]), (&json!("done"), &json!("done")));
    assert_eq!(done.body["work_state_at"], done.body["updated_at"]);
    // Another edit does not move the stamp.
    let renamed = t
        .patch(&path, json!({"title": "칸반 붙이기 끝", "work_state": "done", "status": "done"}))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(renamed.body["work_state_at"], done.body["work_state_at"]);
    assert_ne!(renamed.body["updated_at"], done.body["updated_at"]);

    // Both sent and different, or a value that is no state: refused, nothing changes.
    for bad in [
        json!({"work_state": "todo", "status": "doing"}),
        json!({"work_state": "final"}),
        json!({"work_state": 3}),
        json!({"work_state": "later"}),
    ] {
        let r = t.patch(&path, bad.clone()).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {}", r.text);
    }
    let r = t
        .post(
            "/api/v1/items",
            json!({"kind": "task", "title": "x", "status": "doing", "work_state": "done"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text);
    let now = t.get(&path).await.body["item"].clone();
    assert_eq!((&now["status"], &now["work_state"]), (&json!("done"), &json!("done")));

    // Created with one of them.
    let a = t.create(json!({"kind": "task", "title": "a", "work_state": "doing"})).await;
    assert_eq!((&a["status"], &a["work_state"]), (&json!("doing"), &json!("doing")));
    let b = t.create(json!({"kind": "task", "title": "b", "status": "cancelled"})).await;
    assert_eq!((&b["status"], &b["work_state"]), (&json!("cancelled"), &json!("cancelled")));

    // The change is in the history like any other property edit, and restoring it brings
    // both fields back together.
    let revs = t.get(&format!("{path}/revisions")).await;
    let revs = revs.body["revisions"].as_array().unwrap();
    assert_eq!(revs.len(), 3);
    assert_eq!(revs[2]["snapshot"]["work_state"], "todo");
    let back = t.post(&format!("{path}/revisions/{}/restore", revs[2]["id"]), json!({})).await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text);
    assert_eq!((&back.body["status"], &back.body["work_state"]), (&json!("todo"), &json!("todo")));

    // The other views carry the field.
    let gantt = t.get("/api/v1/gantt").await;
    assert!(
        gantt.body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["work_state"] == g["status"])
    );
    let found = t.search(&format!("q={}", enc("칸반 붙이기"))).await;
    assert_eq!(found.body["results"][0]["item"]["work_state"], "todo");
}

#[tokio::test]
async fn other_kinds_carry_a_work_state_of_their_own() {
    let t = TestApp::new().await;
    let page = t.create(json!({"kind": "page", "title": "설계 문서"})).await;
    assert_eq!(page["work_state"], Value::Null);
    assert_eq!(page["work_state_at"], Value::Null);
    let path = format!("/api/v1/items/{}", id_of(&page));
    let doing = t.patch(&path, json!({"work_state": "doing", "sort_key": 2.5})).await;
    assert_eq!(doing.status, StatusCode::OK, "{}", doing.text);
    assert_eq!(doing.body["work_state"], "doing");
    assert_eq!(doing.body["status"], Value::Null);
    assert_eq!(doing.body["work_state_at"], doing.body["updated_at"]);
    assert_eq!(
        t.get(&format!("{path}/revisions")).await.body["revisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // `null` takes it off the board.
    let cleared = t.patch(&path, json!({"work_state": null})).await;
    assert_eq!(cleared.body["work_state"], Value::Null);
    assert_eq!(cleared.body["work_state_at"], Value::Null);
    assert_eq!(
        t.patch(&path, json!({"work_state": "live"})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let block = t
        .create(json!({"kind": "block", "title": "리뷰", "start_at": "2026-12-09T05:00:00Z", "end_at": "2026-12-09T06:00:00Z", "work_state": "todo"}))
        .await;
    assert_eq!(block["work_state"], "todo");
    assert_eq!(block["work_state_at"], block["created_at"]);
    let timeline = t.get("/api/v1/timeline?from=2026-12-09T00:00:00Z&to=2026-12-10T00:00:00Z").await;
    assert_eq!(timeline.body["events"][0]["work_state"], "todo");

    // The list filter: one state, any, none.
    t.create(json!({"kind": "task", "title": "할 일"})).await;
    t.patch(&path, json!({"work_state": "done"})).await;
    let list = |q: &'static str| {
        let t = &t;
        async move {
            let r = t.get(&format!("/api/v1/items?lite=true&{q}")).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.text);
            let mut titles: Vec<String> = r.body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["title"].as_str().unwrap().to_string())
                .collect();
            titles.sort();
            titles
        }
    };
    assert_eq!(list("work_state=todo").await, vec!["리뷰", "할 일"]);
    assert_eq!(list("work_state=done").await, vec!["설계 문서"]);
    assert_eq!(list("work_state=any").await, vec!["리뷰", "설계 문서", "할 일"]);
    assert_eq!(list("work_state=any&kind=task").await, vec!["할 일"]);
    let memo = t.create(json!({"kind": "page", "title": "메모"})).await;
    assert_eq!(list("work_state=none").await, vec!["메모"]);
    assert_eq!(memo["work_state"], Value::Null);
    assert_eq!(t.get("/api/v1/items?work_state=later").await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_entrys_work_state_survives_the_fold() {
    let t = TestApp::new().await;
    let mut events = session_events().as_array().unwrap().clone();
    let late = events.split_off(4);
    let first = t.ingest("sess-1", Value::Array(events)).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    let before = t.get(&path).await.body["item"].clone();
    assert_eq!(before["work_state"], Value::Null);

    // Put the entry on the board, with a stale If-Match as a board that loaded earlier
    // would send while the session goes on: the fold never writes these fields.
    t.ingest(
        "sess-1",
        json!([{"id": "01X", "ts": "2026-12-09T01:05:00Z", "kind": "prompt", "payload": {"text": "하나 더"}}]),
    )
    .await;
    let stale = before["updated_at"].as_str().unwrap();
    let set = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"work_state": "doing", "sort_key": 1.0})),
            Auth::Cookie,
            &[("if-match", stale)],
        )
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.text);
    assert_eq!(set.body["work_state"], "doing");
    let at = set.body["work_state_at"].clone();
    // Not a locked field, and the entry's own status is untouched.
    assert_eq!(set.body["locked_fields"], json!([]));
    assert_eq!(set.body["status"], "live");

    // Later events of the session (the write-up changes title, body and tags) ...
    t.ingest("sess-1", Value::Array(late)).await;
    let after = t.get(&path).await.body["item"].clone();
    assert_eq!(after["title"], "로그인 5회 실패 시 잠금");
    assert_eq!(
        (&after["work_state"], &after["work_state_at"], &after["sort_key"]),
        (&json!("doing"), &at, &json!(1.0))
    );
    // ... a re-fold of everything ...
    reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    reindex::refold(&t.state.db, &t.state.cfg).await.unwrap();
    // ... and the end of the session leave it where the owner put it.
    t.ingest(
        "sess-1",
        json!([{"id": "01Z", "ts": "2026-12-09T01:20:00Z", "kind": "session_end", "payload": {"reason": "exit"}}]),
    )
    .await;
    let after = t.get(&path).await.body["item"].clone();
    assert_eq!(after["status"], "final");
    assert_eq!(
        (&after["work_state"], &after["work_state_at"], &after["sort_key"]),
        (&json!("doing"), &at, &json!(1.0))
    );
    assert_eq!(after["locked_fields"], json!([]));

    // The journal shows it.
    let day = t.get("/api/v1/journal/2026-12-09").await;
    assert_eq!(day.body["entries"][0]["work_state"], "doing");
}

#[tokio::test]
async fn board_groups_orders_and_cuts_old_finished_work() {
    let t = TestApp::new().await;
    let mk = |title: &'static str, extra: Value| {
        let t = &t;
        async move {
            let mut body = json!({"kind": "task", "title": title});
            for (k, v) in extra.as_object().unwrap() {
                body[k] = v.clone();
            }
            id_of(&t.create(body).await)
        }
    };
    // todo: by sort_key, cards without one last, the most recently moved of those first.
    let t_b = mk("b", json!({"sort_key": 2.0, "project": "shop-api"})).await;
    let t_a = mk("a", json!({"sort_key": 1.0, "project": "shop-api", "tags": ["인증"]})).await;
    let t_old = mk("no key, older", json!({})).await;
    let t_new = mk("no key, newer", json!({"status": "doing"})).await;
    let moved = t.patch(&format!("/api/v1/items/{t_new}"), json!({"work_state": "todo"})).await;
    assert_eq!(moved.status, StatusCode::OK);
    // Other kinds sit in the same columns; items without a state and deleted ones do not.
    let page = id_of(
        &t.create(json!({"kind": "page", "title": "문서", "work_state": "doing", "project": "docs"}))
            .await,
    );
    t.create(json!({"kind": "page", "title": "칸에 없는 문서", "project": "hidden"}))
        .await;
    let gone = mk("지운 일", json!({"project": "trash"})).await;
    assert_eq!(
        t.send(Method::DELETE, &format!("/api/v1/items/{gone}"), None, Auth::Cookie, &[])
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    // done / cancelled: recent ones are shown, old ones only counted.
    let d_new = mk("방금 끝냄", json!({"status": "done"})).await;
    let d_old = mk("오래전에 끝냄", json!({"status": "done"})).await;
    let c_old = mk("오래전에 접음", json!({"status": "cancelled", "project": "shop-api"})).await;
    let long_ago = fmt_ts(now_ms() - 40 * 24 * 60 * 60 * 1000);
    sqlx::query("UPDATE item SET work_state_at = ?1 WHERE id IN (?2, ?3)")
        .bind(&long_ago)
        .bind(&d_old)
        .bind(&c_old)
        .execute(&t.state.db.w)
        .await
        .unwrap();

    let b = t.get("/api/v1/board").await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.text);
    assert_eq!(
        ids(&b.body["columns"]["todo"]),
        vec![t_a.clone(), t_b.clone(), t_new.clone(), t_old.clone()]
    );
    assert_eq!(ids(&b.body["columns"]["doing"]), vec![page.clone()]);
    assert_eq!(ids(&b.body["columns"]["done"]), vec![d_new.clone()]);
    assert!(ids(&b.body["columns"]["cancelled"]).is_empty());
    assert_eq!(b.body["counts"], json!({"planning": 0, "todo": 4, "doing": 1, "ops": 0, "done": 2, "cancelled": 1}));
    assert_eq!(b.body["projects"], json!(["docs", "shop-api"]));
    // Cards are light items.
    let card = &b.body["columns"]["todo"][0];
    assert_eq!(card["work_state"], "todo");
    assert!(card.get("body_md").is_none() && card.get("facts").is_none());
    assert!(card["work_state_at"].is_string());

    // done_days: a wider window, and 0 for everything.
    let wide = t.get("/api/v1/board?done_days=60").await;
    assert_eq!(ids(&wide.body["columns"]["done"]), vec![d_new.clone(), d_old.clone()]);
    let all = t.get("/api/v1/board?done_days=0").await;
    assert_eq!(ids(&all.body["columns"]["cancelled"]), vec![c_old.clone()]);
    assert_eq!(all.body["counts"], b.body["counts"]);

    // Filters narrow columns and counts; the project list stays whole.
    let shop = t.get(&format!("/api/v1/board?project={}", enc("shop-api"))).await;
    assert_eq!(ids(&shop.body["columns"]["todo"]), vec![t_a.clone(), t_b.clone()]);
    assert_eq!(shop.body["counts"], json!({"planning": 0, "todo": 2, "doing": 0, "ops": 0, "done": 0, "cancelled": 1}));
    assert_eq!(shop.body["projects"], json!(["docs", "shop-api"]));
    let tagged = t.get(&format!("/api/v1/board?tag={}", enc("인증"))).await;
    assert_eq!(ids(&tagged.body["columns"]["todo"]), vec![t_a.clone()]);
    let pages = t.get("/api/v1/board?kind=page").await;
    assert_eq!(pages.body["counts"], json!({"planning": 0, "todo": 0, "doing": 1, "ops": 0, "done": 0, "cancelled": 0}));

    // Moving a card: state and position in one PATCH.
    let r = t
        .patch(&format!("/api/v1/items/{t_old}"), json!({"work_state": "doing", "sort_key": 0.5}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["status"], "doing");
    let b = t.get("/api/v1/board").await;
    assert_eq!(ids(&b.body["columns"]["doing"]), vec![t_old.clone(), page.clone()]);
    assert_eq!(ids(&b.body["columns"]["todo"]), vec![t_a, t_b, t_new]);

    for bad in ["done_days=-1", "done_days=many", "kind=card"] {
        assert_eq!(
            t.get(&format!("/api/v1/board?{bad}")).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    // Like the rest of the API, the board needs a login.
    assert_eq!(
        t.send(Method::GET, "/api/v1/board", None, Auth::None, &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ---------------------------------------------------------------------------------------
// Project view
// ---------------------------------------------------------------------------------------

/// A second session of a project: no write-up, two prompts, one edit, a failed test.
fn plain_session(prefix: &str, day: &str, project: &str) -> Value {
    json!([
        {"id": format!("{prefix}1"), "ts": format!("{day}T02:00:00Z"), "kind": "session_start", "payload": {"source": "startup", "project": project, "git_root_name": project, "branch": "fix/sort", "head_sha": null, "model": "m"}},
        {"id": format!("{prefix}2"), "ts": format!("{day}T02:00:10Z"), "kind": "prompt", "payload": {"text": "계속"}},
        {"id": format!("{prefix}3"), "ts": format!("{day}T02:00:20Z"), "kind": "prompt", "payload": {"text": "검색 결과 정렬을 최신순으로 바꿔줘"}},
        {"id": format!("{prefix}4"), "ts": format!("{day}T02:01:00Z"), "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/auth.rs", "agent": false}},
        {"id": format!("{prefix}5"), "ts": format!("{day}T02:01:30Z"), "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/search.rs", "agent": false}},
        {"id": format!("{prefix}6"), "ts": format!("{day}T02:02:00Z"), "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/search.rs", "agent": false}},
        {"id": format!("{prefix}7"), "ts": format!("{day}T02:03:00Z"), "kind": "bash_failed", "payload": {"command": "cargo test search", "exit_code": 101, "error_first_line": "1 failed", "is_test": true}},
        {"id": format!("{prefix}8"), "ts": format!("{day}T02:04:00Z"), "kind": "session_end", "payload": {"reason": "exit"}}
    ])
}

fn project<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no project {name} in {list}"))
}

#[tokio::test]
async fn project_list_and_detail_gather_sessions_items_and_files() {
    let t = TestApp::new().await;
    t.ingest("sess-1", session_events()).await;
    // The session has a name (as the transcript import stores it).
    let title_id = workspace_server::hook_ingest::ids::session_title("sess-1");
    t.ingest(
        "sess-1",
        json!([{"id": title_id, "ts": "2026-12-09T01:13:00Z", "kind": "session_title", "payload": {"title": "로그인 잠금 작업"}}]),
    )
    .await;
    t.ingest("sess-2", plain_session("02", "2026-12-07", "shop-api")).await;
    let task = t
        .create(json!({"kind": "task", "title": "해제 화면", "project": "shop-api", "status": "doing"}))
        .await;
    let memo = t
        .create(json!({"kind": "entry", "title": "직접 쓴 회의록", "project": "shop-api", "start_at": "2026-12-08T05:00:00Z", "end_at": "2026-12-08T05:30:00Z"}))
        .await;
    t.create(json!({"kind": "page", "title": "가이드", "project": "내 문서 A", "work_state": "todo"}))
        .await;
    t.create(json!({"kind": "page", "title": "프로젝트 없는 문서"})).await;
    let off = t
        .send(
            Method::PUT,
            "/api/v1/capture/projects/blocked",
            Some(json!({"state": "off"})),
            Auth::Cookie,
            &[],
        )
        .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.text);

    let list = t.get("/api/v1/projects").await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text);
    let names: Vec<&str> = list.body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 4, "{names:?}");
    // A project without any dated item comes last.
    assert_eq!(names[3], "blocked");
    let shop = project(&list.body, "shop-api");
    assert_eq!(
        shop,
        &json!({
            "name": "shop-api", "count": 4, "root": null, "sessions": 2, "entries": 3, "active_minutes": 7 + 3 + 30,
            "first_at": "2026-12-07T02:00:00.000Z", "last_at": "2026-12-09T01:13:00.000Z", "capture_state": null,
            "work_states": {"planning": 0, "ops": 0, "todo": 0, "doing": 1, "done": 0, "cancelled": 0}, "last_title": "로그인 5회 실패 시 잠금", "hidden": false
        })
    );
    let docs = project(&list.body, "내 문서 A");
    assert_eq!(
        (&docs["sessions"], &docs["entries"], &docs["last_title"]),
        (&json!(0), &json!(0), &Value::Null)
    );
    assert_eq!(docs["work_states"]["todo"], 1);
    assert!(docs["last_at"].is_string());
    assert_eq!(project(&list.body, "")["count"], 1);
    let blocked = project(&list.body, "blocked");
    assert_eq!(
        (&blocked["capture_state"], &blocked["count"], &blocked["last_at"]),
        (&json!("off"), &json!(0), &Value::Null)
    );

    let d = t.get("/api/v1/projects/shop-api").await;
    assert_eq!(d.status, StatusCode::OK, "{}", d.text);
    assert_eq!(&d.body["project"], shop);
    let sessions = d.body["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    // Newest first.
    let s1 = &sessions[0];
    assert_eq!(s1["session_id"], "sess-1");
    assert_eq!(s1["title"], "로그인 잠금 작업");
    assert_eq!(s1["summary"], "로그인 5회 실패 시 잠금");
    assert_eq!(s1["has_narrative"], true);
    assert_eq!(s1["origin"], "live");
    assert_eq!(s1["branch"], "main");
    assert_eq!(s1["days"], json!(["2026-12-09"]));
    assert_eq!(s1["active_minutes"], 7);
    assert_eq!(
        (&s1["first_at"], &s1["last_at"]),
        (&json!("2026-12-09T01:00:00.000Z"), &json!("2026-12-09T01:13:00.000Z"))
    );
    assert_eq!(
        s1["counts"],
        json!({"prompts": 2, "files": 1, "commands": 1, "tests_passed": 1, "tests_failed": 0, "commits": 1})
    );
    assert_eq!(s1["entries"].as_array().unwrap().len(), 1);
    assert!(s1["entries"][0].get("body_md").is_none() && s1["entries"][0].get("facts").is_none());
    let s2 = &sessions[1];
    assert_eq!(s2["session_id"], "sess-2");
    // No name and no write-up: the entry's title, and the first prompt that names work.
    assert_eq!(s2["title"], "검색 결과 정렬을 최신순으로 바꿔줘");
    assert_eq!(s2["summary"], "검색 결과 정렬을 최신순으로 바꿔줘");
    assert_eq!(s2["has_narrative"], false);
    assert_eq!(s2["branch"], "fix/sort");
    assert_eq!(
        s2["counts"],
        json!({"prompts": 2, "files": 2, "commands": 1, "tests_passed": 0, "tests_failed": 1, "commits": 0})
    );
    assert_eq!(s2["entries"][0]["status"], "final");
    // Everything of the project that is not a session entry, the hand-written entry included.
    let mut item_ids = ids(&d.body["items"]);
    item_ids.sort();
    let mut expected = vec![id_of(&task), id_of(&memo)];
    expected.sort();
    assert_eq!(item_ids, expected);
    assert_eq!(
        d.body["top_files"],
        json!([{"path": "src/auth.rs", "edits": 2, "sessions": 2}, {"path": "src/search.rs", "edits": 2, "sessions": 1}])
    );
    assert_eq!(d.body["note"], Value::Null);

    // Names with spaces and Hangul, the group without a project, and what does not exist.
    let docs = t.get(&format!("/api/v1/projects/{}", enc("내 문서 A"))).await;
    assert_eq!(docs.status, StatusCode::OK, "{}", docs.text);
    assert_eq!(docs.body["project"]["name"], "내 문서 A");
    assert_eq!(docs.body["items"][0]["title"], "가이드");
    assert!(docs.body["sessions"].as_array().unwrap().is_empty());
    let none = t.get("/api/v1/projects/~none").await;
    assert_eq!(none.body["project"]["name"], "");
    assert_eq!(none.body["items"][0]["title"], "프로젝트 없는 문서");
    assert_eq!(t.get("/api/v1/projects/nope").await.status, StatusCode::NOT_FOUND);
    assert_eq!(t.get("/api/v1/projects/blocked").await.body["project"]["capture_state"], "off");

    // The project note: made on first write, an ordinary page afterwards.
    let note_path = "/api/v1/projects/shop-api/note";
    let put = |body: &'static str| t.send(Method::PUT, note_path, Some(json!({"body_md": body})), Auth::Cookie, &[]);
    let note = put("가게 API 서버. [[해제 화면]] 진행 중.").await;
    assert_eq!(note.status, StatusCode::OK, "{}", note.text);
    assert_eq!((&note.body["kind"], &note.body["project"]), (&json!("page"), &json!("shop-api")));
    assert_eq!(note.body["source_ref"], "project-note:shop-api");
    assert_eq!(note.body["title"], "shop-api 프로젝트 메모");
    let note_id = id_of(&note.body);
    let again = put("가게 API 서버. 잠금 완료.").await;
    assert_eq!(id_of(&again.body), note_id);
    assert_eq!(again.body["body_md"], "가게 API 서버. 잠금 완료.");
    let d = t.get("/api/v1/projects/shop-api").await;
    assert_eq!(d.body["note"]["id"], note_id.as_str());
    assert_eq!(d.body["note"]["body_md"], "가게 API 서버. 잠금 완료.");
    assert!(!ids(&d.body["items"]).contains(&note_id));
    // The normal item routes work on it: edit, history, search, page list.
    let patched = t
        .patch(&format!("/api/v1/items/{note_id}"), json!({"body_md": "고쳐 쓴 메모"}))
        .await;
    assert_eq!(patched.status, StatusCode::OK);
    assert_eq!(
        t.get(&format!("/api/v1/items/{note_id}/revisions")).await.body["revisions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        titles(&t.search(&format!("q={}", enc("고쳐 쓴 메모"))).await),
        vec!["shop-api 프로젝트 메모"]
    );
    assert_eq!(t.get("/api/v1/projects/shop-api").await.body["note"]["body_md"], "고쳐 쓴 메모");
    // Thrown away and written again: the same page comes back.
    t.send(Method::DELETE, &format!("/api/v1/items/{note_id}"), None, Auth::Cookie, &[])
        .await;
    assert_eq!(t.get("/api/v1/projects/shop-api").await.body["note"], Value::Null);
    let back = put("다시 쓴 메모").await;
    assert_eq!(id_of(&back.body), note_id);
    assert_eq!(back.body["deleted_at"], Value::Null);
}

#[tokio::test]
async fn renaming_a_project_moves_everything_and_later_sessions_follow() {
    let t = TestApp::new().await;
    t.ingest("sess-1", session_events()).await;
    t.ingest("sess-2", plain_session("02", "2026-12-07", "shop-api-scratch")).await;
    let task = id_of(
        &t.create(json!({"kind": "task", "title": "임시 폴더 정리", "project": "shop-api-scratch"}))
            .await,
    );
    for (name, state) in [("shop-api-scratch", "off"), ("shop-api", "on")] {
        t.send(
            Method::PUT,
            &format!("/api/v1/capture/projects/{name}"),
            Some(json!({"state": state})),
            Auth::Cookie,
            &[],
        )
        .await;
    }
    let scratch_note = t
        .send(
            Method::PUT,
            "/api/v1/projects/shop-api-scratch/note",
            Some(json!({"body_md": "임시 폴더"})),
            Auth::Cookie,
            &[],
        )
        .await;

    // Merge the scratch folder into the real project.
    let r = t
        .post("/api/v1/projects/shop-api-scratch/rename", json!({"to": " shop-api "}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!((&r.body["merged"], &r.body["moved"]), (&json!(true), &json!(3)));
    assert_eq!(r.body["project"]["name"], "shop-api");
    assert_eq!(r.body["project"]["sessions"], 2);
    // The decision about the surviving name stands.
    assert_eq!(r.body["project"]["capture_state"], "on");
    let list = t.get("/api/v1/projects").await;
    assert_eq!(list.body["projects"].as_array().unwrap().len(), 1, "{}", list.text);
    let moved = t.get(&format!("/api/v1/items/{task}")).await.body["item"].clone();
    assert_eq!(moved["project"], "shop-api");
    assert_eq!(
        t.get(&format!("/api/v1/items/{task}/revisions")).await.body["revisions"][0]["snapshot"]["project"],
        "shop-api-scratch"
    );
    let d = t.get("/api/v1/projects/shop-api").await;
    let s2 = d.body["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "sess-2")
        .unwrap()
        .clone();
    let entry_id = s2["entries"][0]["id"].as_str().unwrap().to_string();
    let entry = t.get(&format!("/api/v1/items/{entry_id}")).await.body["item"].clone();
    assert_eq!(
        (&entry["project"], &entry["facts"]["project"]),
        (&json!("shop-api"), &json!("shop-api"))
    );
    assert_eq!(entry["locked_fields"], json!([]));
    // The note of the merged folder became the project's note (it had none).
    assert_eq!(d.body["note"]["id"], scratch_note.body["id"]);
    // Found under the new name.
    assert_eq!(
        t.search(&format!("q={}&project=shop-api", enc("임시 폴더 정리"))).await.body["total"],
        1
    );

    // Sessions that still report the old folder name land on the project: a new one, a
    // later event of an old one, and everything again after a re-fold.
    t.ingest("sess-3", plain_session("03", "2026-12-08", "shop-api-scratch")).await;
    t.ingest(
        "sess-2",
        json!([{"id": "029", "ts": "2026-12-07T02:10:00Z", "kind": "prompt", "payload": {"text": "하나 더 고쳐줘"}}]),
    )
    .await;
    reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    let list = t.get("/api/v1/projects").await;
    assert_eq!(list.body["projects"].as_array().unwrap().len(), 1, "{}", list.text);
    assert_eq!(project(&list.body, "shop-api")["sessions"], 3);

    // A plain rename, onto a name with a space and Hangul; the earlier alias follows.
    let r = t.post("/api/v1/projects/shop-api/rename", json!({"to": "가게 API"})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["merged"], false);
    assert_eq!(r.body["project"]["name"], "가게 API");
    assert_eq!(r.body["project"]["capture_state"], "on");
    t.ingest("sess-4", plain_session("04", "2026-12-06", "shop-api-scratch")).await;
    t.ingest("sess-5", plain_session("05", "2026-12-05", "shop-api")).await;
    let list = t.get("/api/v1/projects").await;
    assert_eq!(list.body["projects"].as_array().unwrap().len(), 1, "{}", list.text);
    let d = t.get(&format!("/api/v1/projects/{}", enc("가게 API"))).await;
    assert_eq!(d.body["project"]["sessions"], 5);
    assert_eq!(d.body["note"]["source_ref"], "project-note:가게 API");
    // Back to the old name: that name is a project again, not an alias of itself.
    let r = t
        .post(&format!("/api/v1/projects/{}/rename", enc("가게 API")), json!({"to": "shop-api"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    t.ingest("sess-6", plain_session("06", "2026-12-04", "shop-api")).await;
    let list = t.get("/api/v1/projects").await;
    assert_eq!(project(&list.body, "shop-api")["sessions"], 6);
    assert_eq!(list.body["projects"].as_array().unwrap().len(), 1, "{}", list.text);

    // Refusals.
    assert_eq!(
        t.post("/api/v1/projects/nope/rename", json!({"to": "x"})).await.status,
        StatusCode::NOT_FOUND
    );
    for bad in [json!({"to": "  "}), json!({}), json!({"to": "~none"})] {
        let r = t.post("/api/v1/projects/shop-api/rename", bad.clone()).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {}", r.text);
    }
    // Renaming onto itself changes nothing.
    let same = t.post("/api/v1/projects/shop-api/rename", json!({"to": "shop-api"})).await;
    assert_eq!((same.status, &same.body["moved"]), (StatusCode::OK, &json!(0)));
}

// ---------------------------------------------------------------------------------------
// Decisions on the contract questions raised by the web UI (docs/api-v1.md changelog)
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn lite_list_is_complete_and_title_lookup_is_exact() {
    let t = TestApp::new().await;
    // More pages than the default page size of the full list.
    let mut tx = t.state.db.begin().await.unwrap();
    for n in 0..520 {
        let mut rec = workspace_server::items::ItemRec::blank(workspace_core::Kind::Page);
        rec.title = format!("문서 {n:03}");
        rec.body_md = "본문 ".repeat(50);
        rec.sort_key = Some(n as f64);
        rec.created_at = "2026-12-01T00:00:00.000Z".into();
        rec.updated_at = rec.created_at.clone();
        workspace_server::items::insert_item(&mut tx, &mut rec).await.unwrap();
    }
    tx.commit().await.unwrap();

    // The full list pages at 500 by default; the lite list (trees, pickers) returns everything.
    let full = t.get("/api/v1/items?kind=page").await;
    assert_eq!(full.body["items"].as_array().unwrap().len(), 500);
    assert!(full.body["items"][0]["body_md"].as_str().unwrap().starts_with("본문"));
    let lite = t.get("/api/v1/items?kind=page&lite=true").await;
    let items = lite.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 520);
    assert_eq!(items[519]["title"], "문서 519");
    assert!(items.iter().all(|i| i.get("body_md").is_none() && i.get("facts").is_none()));
    assert!(
        lite.text.len() < full.text.len(),
        "a lite list is smaller although it has more rows"
    );
    // An explicit limit still applies, and the maximum is 5000.
    assert_eq!(
        t.get("/api/v1/items?kind=page&lite=true&limit=3").await.body["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Exact title lookup for `[[Title]]` links.
    let target = t.create(json!({"kind": "page", "title": "회의록 모음", "body_md": "내용"})).await;
    t.create(json!({"kind": "task", "title": "회의록 모음"})).await;
    let hit = t.get(&format!("/api/v1/items?title={}&lite=true", enc("회의록 모음"))).await;
    assert_eq!(hit.body["items"].as_array().unwrap().len(), 2, "every kind with that title");
    let hit = t
        .get(&format!("/api/v1/items?kind=page&title={}&lite=true", enc("회의록 모음")))
        .await;
    assert_eq!(hit.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(hit.body["items"][0]["id"], target["id"]);
    // Exact, not substring; NFD input is normalised like stored titles are.
    assert_eq!(
        t.get(&format!("/api/v1/items?title={}", enc("회의록"))).await.body["items"],
        json!([])
    );
    let nfd = "\u{1112}\u{116c}\u{110b}\u{1174}\u{1105}\u{1169}\u{11a8} \u{1106}\u{1169}\u{110b}\u{1173}\u{11b7}";
    assert_eq!(
        t.get(&format!("/api/v1/items?kind=page&title={}", enc(nfd))).await.body["items"][0]["id"],
        target["id"]
    );
    // Items in the trash are not found by title.
    t.send(
        Method::DELETE,
        &format!("/api/v1/items/{}", id_of(&target)),
        None,
        Auth::Cookie,
        &[],
    )
    .await;
    assert_eq!(
        t.get(&format!("/api/v1/items?kind=page&title={}", enc("회의록 모음"))).await.body["items"],
        json!([])
    );

    // The title index answers both the list filter and the `[[...]]` resolution on save.
    for sql in [
        "SELECT id FROM item i WHERE i.deleted_at IS NULL AND i.kind = ?1 AND i.title = ?1",
        workspace_server::items::RESOLVE_TITLE_SQL,
    ] {
        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .bind("x")
            .fetch_all(&t.state.db.r)
            .await
            .unwrap();
        let text = plan.iter().map(|r| r.3.as_str()).collect::<Vec<_>>().join(" | ");
        assert!(text.contains("SEARCH") && text.contains("item_title"), "{text}");
        assert!(!text.contains("SCAN"), "{text}");
    }
}

#[tokio::test]
async fn post_accepts_source_but_not_claude_code() {
    let t = TestApp::new().await;
    assert_eq!(t.create(json!({"kind": "entry", "title": "기본"})).await["source"], "manual");
    for source in ["manual", "claude_chat", "import"] {
        let item = t.create(json!({"kind": "entry", "title": "출처", "source": source})).await;
        assert_eq!(item["source"], source);
        assert_eq!(item["source_ref"], Value::Null);
    }
    // Session entries come from the ingest only.
    for bad in ["claude_code", "robot"] {
        let r = t
            .post("/api/v1/items", json!({"kind": "entry", "title": "거절", "source": bad}))
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(r.body["error"], "validation");
    }
    // `source` cannot be changed afterwards: a PATCH ignores it.
    let item = t.create(json!({"kind": "entry", "title": "고정"})).await;
    let r = t
        .patch(
            &format!("/api/v1/items/{}", id_of(&item)),
            json!({"source": "import", "title": "고정 2"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["source"], "manual");
    assert_eq!(r.body["title"], "고정 2");
}

#[tokio::test]
async fn day_note_is_created_with_post_and_replaced_after_delete() {
    let t = TestApp::new().await;
    // Without local_date the note is for today.
    let today = t.get("/api/v1/me").await.body["today"].as_str().unwrap().to_string();
    let note = t.create(json!({"kind": "day", "body_md": "오늘 한 줄"})).await;
    assert_eq!(note["local_date"], today.as_str());
    assert_eq!(t.get("/api/v1/journal/today").await.body["day"]["id"], note["id"]);
    // A second one is refused and names the existing note, which the client then PATCHes.
    let dup = t.post("/api/v1/items", json!({"kind": "day", "local_date": today})).await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    assert_eq!(dup.body["current"]["id"], note["id"]);
    // Once the note is in the trash the date is free again.
    let del = t
        .send(Method::DELETE, &format!("/api/v1/items/{}", id_of(&note)), None, Auth::Cookie, &[])
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert_eq!(t.get("/api/v1/journal/today").await.body["day"], Value::Null);
    let again = t.create(json!({"kind": "day", "local_date": today, "body_md": "새 메모"})).await;
    assert_ne!(again["id"], note["id"]);
    // Restoring the old one would make two notes for one day: refused.
    let restore = t.post(&format!("/api/v1/items/{}/restore", id_of(&note)), json!({})).await;
    assert_eq!(restore.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn deleting_a_task_takes_its_subtree_and_blocks_to_the_trash() {
    let t = TestApp::new().await;
    let parent = t.create(json!({"kind": "task", "title": "상위"})).await;
    let child = t
        .create(json!({"kind": "task", "title": "하위", "parent_id": id_of(&parent)}))
        .await;
    let block = t
        .create(json!({"kind": "block", "title": "하위 작업 시간", "parent_id": id_of(&child), "start_at": "2026-12-09T01:00:00Z", "end_at": "2026-12-09T02:00:00Z"}))
        .await;
    let sibling = t.create(json!({"kind": "task", "title": "남는 태스크"})).await;
    // A child that was already in the trash keeps its own deletion.
    let early = t
        .create(json!({"kind": "task", "title": "먼저 지움", "parent_id": id_of(&parent)}))
        .await;
    t.send(Method::DELETE, &format!("/api/v1/items/{}", id_of(&early)), None, Auth::Cookie, &[])
        .await;

    let del = t
        .send(
            Method::DELETE,
            &format!("/api/v1/items/{}", id_of(&parent)),
            None,
            Auth::Cookie,
            &[],
        )
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    let gantt = t.get("/api/v1/gantt").await;
    assert_eq!(gantt.body["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(gantt.body["tasks"][0]["id"], sibling["id"]);
    let tl = t.get("/api/v1/timeline?from=2026-12-09T00:00:00Z&to=2026-12-10T00:00:00Z").await;
    assert_eq!(tl.body["events"], json!([]));
    // The items are still readable by id, with deleted_at set to the same instant.
    let p = t.get(&format!("/api/v1/items/{}", id_of(&parent))).await.body["item"]["deleted_at"].clone();
    assert!(p.is_string());
    for id in [id_of(&child), id_of(&block)] {
        assert_eq!(t.get(&format!("/api/v1/items/{id}")).await.body["item"]["deleted_at"], p);
    }

    // Restoring the parent restores what went with it, not what was deleted earlier.
    let r = t.post(&format!("/api/v1/items/{}/restore", id_of(&parent)), json!({})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["deleted_at"], Value::Null);
    assert_eq!(t.get("/api/v1/gantt").await.body["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(
        t.get("/api/v1/timeline?from=2026-12-09T00:00:00Z&to=2026-12-10T00:00:00Z")
            .await
            .body["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(t.get(&format!("/api/v1/items/{}", id_of(&early))).await.body["item"]["deleted_at"].is_string());
}

#[tokio::test]
async fn search_results_carry_a_date_that_matches_the_date_filter() {
    let t = TestApp::new().await;
    let today = t.get("/api/v1/me").await.body["today"].as_str().unwrap().to_string();
    let yesterday = workspace_core::time::add_days(&today, -1).unwrap();
    let tomorrow = workspace_core::time::add_days(&today, 1).unwrap();
    t.create(json!({"kind": "page", "title": "날짜 없는 문서", "body_md": "검색대상 문서"}))
        .await;
    t.create(json!({"kind": "entry", "title": "지난 기록", "body_md": "검색대상 기록", "start_at": "2026-11-20T03:00:00Z"}))
        .await;

    let r = t.search(&format!("q={}", enc("검색대상"))).await;
    assert_eq!(r.body["total"], 2);
    let date_of = |title: &str| -> String {
        r.body["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["item"]["title"] == title)
            .unwrap()["date"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // An entry is filed under its journal day; a page under the journal day of its last change.
    assert_eq!(date_of("지난 기록"), "2026-11-20");
    assert_eq!(date_of("날짜 없는 문서"), today);

    // The filter uses the same date, so a result never falls outside the range it is shown in.
    let q = format!("q={}", enc("검색대상"));
    assert_eq!(titles(&t.search(&format!("{q}&from={today}")).await), vec!["날짜 없는 문서"]);
    assert_eq!(
        titles(&t.search(&format!("{q}&from={today}&to={today}")).await),
        vec!["날짜 없는 문서"]
    );
    assert_eq!(titles(&t.search(&format!("{q}&to={yesterday}")).await), vec!["지난 기록"]);
    assert_eq!(t.search(&format!("{q}&from={tomorrow}")).await.body["total"], 0);
    assert_eq!(titles(&t.search("from=2026-11-20&to=2026-11-20").await), vec!["지난 기록"]);
}

#[tokio::test]
async fn patch_without_if_match_always_applies() {
    let t = TestApp::new().await;
    let page = t.create(json!({"kind": "page", "title": "처음"})).await;
    let path = format!("/api/v1/items/{}", id_of(&page));
    // Two writers that do not send If-Match: last write wins, both leave a revision.
    assert_eq!(t.patch(&path, json!({"title": "둘째"})).await.status, StatusCode::OK);
    assert_eq!(t.patch(&path, json!({"tags": ["가"]})).await.status, StatusCode::OK);
    let revs = t.get(&format!("{path}/revisions")).await;
    assert_eq!(revs.body["revisions"].as_array().unwrap().len(), 2);
    // `If-Match: *` and a quoted value are accepted forms.
    let cur = t.get(&path).await.body["item"]["updated_at"].as_str().unwrap().to_string();
    let quoted = format!("\"{cur}\"");
    let r = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "셋째"})),
            Auth::Cookie,
            &[("if-match", &quoted)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "넷째"})),
            Auth::Cookie,
            &[("if-match", "*")],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn every_response_carries_the_common_security_headers() {
    let t = TestApp::new().await;
    for (path, auth) in [
        ("/", Auth::None),
        ("/journal/2026-12-09", Auth::None),
        ("/assets/missing.js", Auth::None),
        ("/api/v1/me", Auth::None),
        ("/api/v1/me", Auth::Cookie),
        ("/api/v1/journal/today", Auth::Bearer),
        ("/api/nope", Auth::None),
    ] {
        let r = t.send(Method::GET, path, None, auth, &[]).await;
        assert_eq!(r.headers.get("x-content-type-options").unwrap(), "nosniff", "{path}");
        assert_eq!(r.headers.get("x-frame-options").unwrap(), "DENY", "{path}");
        assert_eq!(r.headers.get("referrer-policy").unwrap(), "same-origin", "{path}");
    }
}

// ---------------------------------------------------------------------------------------
// Regression tests for docs/review/2026-12-09-findings.json
// ---------------------------------------------------------------------------------------

async fn tag_id(t: &TestApp, name: &str) -> i64 {
    t.get("/api/v1/tags").await.body["tags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == name)
        .unwrap_or_else(|| panic!("no tag {name}"))["id"]
        .as_i64()
        .unwrap()
}

async fn tag_names(t: &TestApp) -> Vec<String> {
    t.get("/api/v1/tags").await.body["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_renamed_or_merged_tag_does_not_come_back_on_the_next_fold() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["인증"]));

    // Rename the tag the narrative named.
    let renamed = t
        .patch(&format!("/api/v1/tags/{}", tag_id(&t, "인증").await), json!({"name": "auth"}))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["auth"]));

    // The next event of that session re-folds it: the old name stays gone.
    let more = t
        .ingest(
            "sess-1",
            json!([{"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/lock.rs", "agent": false}}]),
        )
        .await;
    assert_eq!(more.body["accepted"], 1);
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["auth"]));
    assert_eq!(tag_names(&t).await, vec!["auth"]);

    // So does a full re-fold of every stored session.
    reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["auth"]));
    assert_eq!(tag_names(&t).await, vec!["auth"]);

    // A later narrative that names the old tag again plus a new one adds only the new one.
    t.ingest(
        "sess-1",
        json!([{"id": "02B", "ts": "2026-12-09T01:16:00Z", "kind": "narrative", "payload": {"summary": "잠금 해제까지", "tags": ["인증", "보안"]}}]),
    )
    .await;
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["auth", "보안"]));

    // Merge: 보안 into auth. Neither comes back.
    let merged = t
        .patch(&format!("/api/v1/tags/{}", tag_id(&t, "보안").await), json!({"name": "auth"}))
        .await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.text);
    t.ingest(
        "sess-1",
        json!([{"id": "02C", "ts": "2026-12-09T01:17:00Z", "kind": "stop", "payload": {"last_assistant_message": "끝"}}]),
    )
    .await;
    reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(t.get(&path).await.body["item"]["tags"], json!(["auth"]));
    assert_eq!(tag_names(&t).await, vec!["auth"]);
}

#[tokio::test]
async fn merging_a_tag_leaves_a_revision_on_the_items_that_carried_it() {
    let t = TestApp::new().await;
    let a = t.create(json!({"kind": "page", "title": "가", "tags": ["초안"]})).await;
    let b = t.create(json!({"kind": "page", "title": "나", "tags": ["draft"]})).await;
    let merged = t
        .patch(&format!("/api/v1/tags/{}", tag_id(&t, "초안").await), json!({"name": "draft"}))
        .await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.text);
    assert_eq!(
        t.get(&format!("/api/v1/items/{}", id_of(&a))).await.body["item"]["tags"],
        json!(["draft"])
    );
    // The item that lost its tag name can be told apart: its history holds the old tags.
    let revs = t.get(&format!("/api/v1/items/{}/revisions", id_of(&a))).await;
    let revs = revs.body["revisions"].as_array().unwrap().clone();
    assert_eq!(revs.len(), 1);
    assert_eq!(revs[0]["actor"], "user");
    assert_eq!(revs[0]["snapshot"]["tags"], json!(["초안"]));
    // The item that already had the target tag did not change and has no revision.
    let revs = t.get(&format!("/api/v1/items/{}/revisions", id_of(&b))).await;
    assert_eq!(revs.body["revisions"].as_array().unwrap().len(), 0);
    // A plain rename changes no item and writes none.
    t.patch(&format!("/api/v1/tags/{}", tag_id(&t, "draft").await), json!({"name": "원고"}))
        .await;
    let revs = t.get(&format!("/api/v1/items/{}/revisions", id_of(&b))).await;
    assert_eq!(revs.body["revisions"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn status_and_journal_day_set_by_the_owner_survive_the_next_fold() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    let before = t.get(&path).await.body["item"].clone();
    assert_eq!(before["status"], "live");
    assert_eq!(before["local_date"], "2026-12-09");

    // The owner hides the session and files it under the day before.
    let edited = t.patch(&path, json!({"status": "trivial", "local_date": "2026-12-08"})).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text);
    assert_eq!(edited.body["locked_fields"], json!(["status", "local_date"]));
    // The change is in the history.
    let revs = t.get(&format!("{path}/revisions")).await;
    assert_eq!(revs.body["revisions"][0]["actor"], "user");
    assert_eq!(revs.body["revisions"][0]["snapshot"]["status"], "live");
    assert_eq!(revs.body["revisions"][0]["snapshot"]["local_date"], "2026-12-09");

    // More activity, and the session ends: the fold would say `final` on 2026-12-09.
    let more = t
        .ingest(
            "sess-1",
            json!([
                {"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/lock.rs", "agent": false}},
                {"id": "02B", "ts": "2026-12-09T01:16:00Z", "kind": "session_end", "payload": {"reason": "prompt_input_exit"}}
            ]),
        )
        .await;
    assert_eq!(more.body["accepted"], 2);
    assert_eq!(more.body["entry_ids"], json!([id]), "still the same entry");
    let item = t.get(&path).await.body["item"].clone();
    assert_eq!(item["status"], "trivial");
    assert_eq!(item["local_date"], "2026-12-08");
    // Facts keep following the session.
    assert_eq!(item["facts"]["files"].as_array().unwrap().len(), 2);
    // The entry is on the journal page the owner chose.
    let day = t.get("/api/v1/journal/2026-12-08").await;
    assert_eq!(day.body["entries"].as_array().unwrap().len(), 1);
    assert_eq!(
        t.get("/api/v1/journal/2026-12-09").await.body["entries"].as_array().unwrap().len(),
        0
    );

    // A full re-fold keeps the owner's choice too.
    reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    let item = t.get(&path).await.body["item"].clone();
    assert_eq!(
        (item["status"].as_str(), item["local_date"].as_str()),
        (Some("trivial"), Some("2026-12-08"))
    );

    // Unlocking hands both back to the fold at once.
    let unlocked = t.patch(&path, json!({"locked_fields": []})).await;
    assert_eq!(unlocked.status, StatusCode::OK, "{}", unlocked.text);
    assert_eq!(unlocked.body["status"], "final");
    assert_eq!(unlocked.body["local_date"], "2026-12-09");
}

#[tokio::test]
async fn if_match_on_a_locked_field_is_not_broken_by_new_facts() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    let stamp0 = t.get(&path).await.body["item"]["updated_at"].as_str().unwrap().to_string();

    // The owner writes the body (locks it) and keeps the editor open.
    let mine = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"body_md": "내 글 1"})),
            Auth::Cookie,
            &[("if-match", &stamp0)],
        )
        .await;
    assert_eq!(mine.status, StatusCode::OK, "{}", mine.text);
    let stamp1 = mine.body["updated_at"].as_str().unwrap().to_string();

    // The session goes on: the hook adds a fact and bumps updated_at.
    t.ingest(
        "sess-1",
        json!([{"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/lock.rs", "agent": false}}]),
    )
    .await;
    let now = t.get(&path).await.body["item"].clone();
    assert_ne!(now["updated_at"], stamp1.as_str());
    assert_eq!(now["body_md"], "내 글 1");

    // Saving the locked body with the older stamp works: only the hook wrote in between.
    let again = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"body_md": "내 글 2"})),
            Auth::Cookie,
            &[("if-match", &stamp1)],
        )
        .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text);
    assert_eq!(again.body["body_md"], "내 글 2");
    assert_eq!(again.body["facts"]["files"].as_array().unwrap().len(), 2);
    let stamp2 = again.body["updated_at"].as_str().unwrap().to_string();

    // A field the fold may have rewritten is still a conflict with a stale stamp.
    let title = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "내 제목"})),
            Auth::Cookie,
            &[("if-match", &stamp1)],
        )
        .await;
    assert_eq!(title.status, StatusCode::CONFLICT, "{}", title.text);
    // And so is the locked body when the owner saved it elsewhere in between.
    let stale = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"body_md": "다른 창의 글"})),
            Auth::Cookie,
            &[("if-match", &stamp1)],
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.text);
    assert_eq!(stale.body["current"]["body_md"], "내 글 2");
    // With the current stamp everything is accepted as before.
    let ok = t
        .send(
            Method::PATCH,
            &path,
            Some(json!({"title": "내 제목"})),
            Auth::Cookie,
            &[("if-match", &stamp2)],
        )
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);

    // Manual items keep the strict rule.
    let page = t.create(json!({"kind": "page", "title": "문서", "body_md": "하나"})).await;
    let page_path = format!("/api/v1/items/{}", id_of(&page));
    let old_stamp = page["updated_at"].as_str().unwrap().to_string();
    t.patch(&page_path, json!({"body_md": "둘"})).await;
    let conflict = t
        .send(
            Method::PATCH,
            &page_path,
            Some(json!({"body_md": "셋"})),
            Auth::Cookie,
            &[("if-match", &old_stamp)],
        )
        .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn unlocking_the_body_hands_it_back_at_once_and_clears_pending() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let path = format!("/api/v1/items/{id}");
    t.patch(&path, json!({"body_md": "내가 쓴 본문"})).await;
    t.ingest(
        "sess-1",
        json!([{"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "narrative", "payload": {"summary": "둘째 요약"}}]),
    )
    .await;
    let locked = t.get(&path).await.body["item"].clone();
    assert_eq!(locked["body_md"], "내가 쓴 본문");
    assert!(locked["pending_md"].as_str().unwrap().contains("둘째 요약"));

    let unlocked = t.patch(&path, json!({"locked_fields": []})).await;
    assert_eq!(unlocked.status, StatusCode::OK, "{}", unlocked.text);
    assert_eq!(unlocked.body["locked_fields"], json!([]));
    assert!(unlocked.body["body_md"].as_str().unwrap().contains("둘째 요약"));
    assert_eq!(unlocked.body["pending_md"], Value::Null);
    // The owner's text is still in the history.
    let revs = t.get(&format!("{path}/revisions")).await;
    assert!(
        revs.body["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["snapshot"]["body_md"] == "내가 쓴 본문")
    );
    // Later events keep it clear.
    t.ingest(
        "sess-1",
        json!([{"id": "02B", "ts": "2026-12-09T01:16:00Z", "kind": "narrative", "payload": {"summary": "셋째 요약"}}]),
    )
    .await;
    let item = t.get(&path).await.body["item"].clone();
    assert!(item["body_md"].as_str().unwrap().contains("셋째 요약"));
    assert_eq!(item["pending_md"], Value::Null);
}

#[tokio::test]
async fn an_entry_in_the_trash_is_not_reported_as_an_entry_of_the_session() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    let del = t
        .send(Method::DELETE, &format!("/api/v1/items/{id}"), None, Auth::Cookie, &[])
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT, "{}", del.text);
    let more = t
        .ingest(
            "sess-1",
            json!([{"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/lock.rs", "agent": false}}]),
        )
        .await;
    assert_eq!(more.body["accepted"], 1);
    assert_eq!(more.body["entry_ids"], json!([]));
    // A replay answers the same.
    let replay = t
        .ingest(
            "sess-1",
            json!([{"id": "02A", "ts": "2026-12-09T01:15:00Z", "kind": "file_edit", "payload": {}}]),
        )
        .await;
    assert_eq!(replay.body["entry_ids"], json!([]));
    // The entry stays in the trash and still received the fact.
    let trashed = t.get(&format!("/api/v1/items/{id}")).await;
    assert!(trashed.body["item"]["deleted_at"].is_string(), "{}", trashed.text);
    let restored = t.post(&format!("/api/v1/items/{id}/restore"), json!({})).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    assert_eq!(restored.body["facts"]["files"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn restoring_an_item_whose_parent_is_in_the_trash_moves_it_to_the_top_level() {
    let t = TestApp::new().await;
    let parent = t.create(json!({"kind": "page", "title": "부모"})).await;
    let child = t
        .create(json!({"kind": "page", "title": "자식", "parent_id": id_of(&parent)}))
        .await;
    let grandchild = t.create(json!({"kind": "page", "title": "손자", "parent_id": id_of(&child)})).await;
    // Deleting the parent takes the subtree along.
    let del = t
        .send(
            Method::DELETE,
            &format!("/api/v1/items/{}", id_of(&parent)),
            None,
            Auth::Cookie,
            &[],
        )
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);

    // Restore only the child: its parent is still in the trash.
    let restored = t.post(&format!("/api/v1/items/{}/restore", id_of(&child)), json!({})).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    assert_eq!(restored.body["parent_id"], Value::Null);
    let roots = t.get("/api/v1/items?kind=page&parent_id=root").await;
    let root_ids: Vec<String> = roots.body["items"].as_array().unwrap().iter().map(id_of).collect();
    assert_eq!(root_ids, vec![id_of(&child)]);
    // Its own subtree came back under it.
    let kids = t.get(&format!("/api/v1/items?parent_id={}", id_of(&child))).await;
    let kid_ids: Vec<String> = kids.body["items"].as_array().unwrap().iter().map(id_of).collect();
    assert_eq!(kid_ids, vec![id_of(&grandchild)]);

    // A child restored while its parent is alive keeps the parent.
    let p2 = t.create(json!({"kind": "page", "title": "부모2"})).await;
    let c2 = t.create(json!({"kind": "page", "title": "자식2", "parent_id": id_of(&p2)})).await;
    t.send(Method::DELETE, &format!("/api/v1/items/{}", id_of(&c2)), None, Auth::Cookie, &[])
        .await;
    let back = t.post(&format!("/api/v1/items/{}/restore", id_of(&c2)), json!({})).await;
    assert_eq!(back.body["parent_id"], id_of(&p2).as_str());
}

#[tokio::test]
async fn one_malformed_event_does_not_fail_the_batch() {
    let t = TestApp::new().await;
    let r = t
        .ingest(
            "sess-1",
            json!([
                {"id": "01A", "ts": "2026-12-09T01:00:00Z", "kind": "session_start", "payload": {"project": "shop-api"}},
                {"id": "01B", "ts": null, "kind": "prompt", "payload": {"text": "시각이 없는 이벤트"}},
                {"id": 12345, "ts": "2026-12-09T01:01:00Z", "kind": "prompt", "payload": {"text": "숫자 id"}},
                {"id": "01D", "ts": "2026-12-09T01:02:00Z", "kind": null, "payload": {}},
                {"id": "01E", "ts": 1765242000, "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/a.rs"}},
                "이벤트가 아닌 값",
                null,
                {"id": "01F", "ts": "2026-12-09T01:03:00Z", "kind": "prompt", "payload": "객체가 아닌 payload"},
                {"id": "01G", "ts": "2026-12-09T01:04:00Z", "kind": "file_edit", "payload": {"tool": "Edit", "path": "src/b.rs"}}
            ]),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // Stored: 01A, 01B and 01E (receive time), 01F, 01G. Skipped: no usable id, no kind, not an object.
    assert_eq!(r.body["accepted"], 5);
    let stored: Vec<String> = sqlx::query_scalar("SELECT id FROM session_event ORDER BY id")
        .fetch_all(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(stored, vec!["01A", "01B", "01E", "01F", "01G"]);
    // The readable events made it into an entry.
    let (files,): (String,) = sqlx::query_as("SELECT facts FROM item WHERE source_ref = 'sess-1#2026-12-09'")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert!(files.contains("src/b.rs"), "{files}");

    // A body that is not a batch at all is still refused.
    let bad = t
        .send(
            Method::POST,
            "/api/v1/ingest/claude-code/sessions/sess-1/events",
            Some(json!(["not", "an", "object"])),
            Auth::Bearer,
            &[],
        )
        .await;
    assert!(bad.status.is_client_error(), "{}", bad.text);
}

#[tokio::test]
async fn reindex_applies_the_current_redaction_rules_to_stored_events() {
    let t = TestApp::new().await;
    let first = t.ingest("sess-1", session_events()).await;
    let id = first.body["entry_ids"][0].as_str().unwrap().to_string();
    // A command stored when the rules did not know this form yet.
    sqlx::query(
        "INSERT INTO session_event (id, session_id, ts, kind, payload, received_at) VALUES \
         ('01Z', 'sess-1', '2026-12-09T01:05:00.000Z', 'bash', ?1, '2026-12-09T01:05:01.000Z')",
    )
    .bind(json!({"command": "curl -u deploy:curlpass99 https://api.example.com/deploy", "status": "failed", "exit_code": 22, "error": "password=Tr0ub4dor&9xTail rejected"}).to_string())
    .execute(&t.state.db.w)
    .await
    .unwrap();
    // An automatic revision that holds the secret as well.
    sqlx::query(
        "INSERT INTO item_rev (item_pk, rev_at, actor, snapshot) SELECT pk, '2026-12-09T01:06:00.000Z', 'hook', ?2 FROM item WHERE id = ?1",
    )
    .bind(&id)
    .bind(json!({"id": id, "body_md": "실행: curl -u deploy:curlpass99 https://api.example.com/deploy"}).to_string())
    .execute(&t.state.db.w)
    .await
    .unwrap();

    let r = reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap();
    assert_eq!(r.redacted, 2);
    let leaks: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM session_event WHERE payload LIKE '%curlpass99%' OR payload LIKE '%9xTail%') \
         + (SELECT COUNT(*) FROM item_rev WHERE snapshot LIKE '%curlpass99%') \
         + (SELECT COUNT(*) FROM item WHERE body_md LIKE '%curlpass99%' OR facts LIKE '%curlpass99%' OR facts LIKE '%9xTail%' OR search_extra LIKE '%curlpass99%')",
    )
    .fetch_one(&t.state.db.r)
    .await
    .unwrap();
    assert_eq!(leaks, 0);
    assert_eq!(t.search("q=curlpass99").await.body["total"], 0);
    // The command itself is still in the entry, with the secret masked.
    let item = t.get(&format!("/api/v1/items/{id}")).await.body["item"].clone();
    assert!(item["facts"].to_string().contains("curl -u [REDACTED]"), "{}", item["facts"]);
    // Nothing left to do the second time.
    assert_eq!(reindex::reindex(&t.state.db, &t.state.cfg).await.unwrap().redacted, 0);
}

#[tokio::test]
async fn clear_demo_goes_by_the_seed_stamp_and_never_erases_owner_work() {
    let t = TestApp::new().await;
    demo_data::seed_demo(&t.state.db, &t.state.cfg).await.unwrap();

    // The owner uses the ordinary word 샘플 as a tag on real items...
    let mine = t
        .create(json!({"kind": "page", "title": "시료 샘플 목록", "body_md": "진짜 내용", "tags": ["샘플"]}))
        .await;
    // ...files a real page under a sample page...
    let roots = t.get("/api/v1/items?kind=page&parent_id=root").await;
    let sample_root = roots.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["title"] == "workspace 시작하기 (샘플)")
        .unwrap()
        .clone();
    let filed = t
        .create(json!({"kind": "page", "title": "샘플 아래에 둔 내 문서", "parent_id": id_of(&sample_root)}))
        .await;
    // ...rewrites a sample page into real content...
    let search_page = t.search(&format!("q={}", enc("한국어 검색 메모"))).await.body["results"][0]["item"].clone();
    let rewritten_id = id_of(&search_page);
    let rewritten = t
        .patch(
            &format!("/api/v1/items/{rewritten_id}"),
            json!({"body_md": "내가 다시 쓴 진짜 메모"}),
        )
        .await;
    assert_eq!(rewritten.status, StatusCode::OK, "{}", rewritten.text);
    // ...and edits a sample session entry.
    let entries = t.get(&format!("/api/v1/items?kind=entry&tag={}&limit=1000", enc("샘플"))).await;
    let entry = entries.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["source"] == "claude_code" && e["locked_fields"] == json!([]))
        .unwrap()
        .clone();
    let entry_id = id_of(&entry);
    t.patch(&format!("/api/v1/items/{entry_id}"), json!({"body_md": "샘플 일지에 내가 쓴 글"}))
        .await;
    // The stamp is not part of the API: it cannot be read or set.
    assert!(mine.get("demo_at").is_none());
    let forged = t
        .patch(
            &format!("/api/v1/items/{}", id_of(&mine)),
            json!({"demo_at": "2026-01-01T00:00:00.000Z", "title": "시료 샘플 목록"}),
        )
        .await;
    assert_ne!(forged.status, StatusCode::INTERNAL_SERVER_ERROR);
    let stamped: Option<String> = sqlx::query_scalar("SELECT demo_at FROM item WHERE id = ?1")
        .bind(id_of(&mine))
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(stamped, None);

    let report = demo_data::clear_demo(&t.state.db).await.unwrap();
    assert_eq!(report.moved_to_trash, 2);
    assert!(report.removed > 40);

    // Owner items are untouched.
    let kept = t.get(&format!("/api/v1/items/{}", id_of(&mine))).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.text);
    assert_eq!(kept.body["item"]["body_md"], "진짜 내용");
    assert_eq!(kept.body["item"]["tags"], json!(["샘플"]));
    let filed_now = t.get(&format!("/api/v1/items/{}", id_of(&filed))).await;
    assert_eq!(filed_now.status, StatusCode::OK);
    assert_eq!(filed_now.body["item"]["parent_id"], Value::Null);
    // What the owner wrote into sample items is in the trash, with its history, not erased.
    let live: Vec<String> = t.get("/api/v1/items?limit=1000").await.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(id_of)
        .collect();
    let mut expect_live = vec![id_of(&mine), id_of(&filed)];
    expect_live.sort();
    let mut live_sorted = live.clone();
    live_sorted.sort();
    assert_eq!(live_sorted, expect_live);
    let back = t.post(&format!("/api/v1/items/{rewritten_id}/restore"), json!({})).await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text);
    assert_eq!(back.body["body_md"], "내가 다시 쓴 진짜 메모");
    assert!(
        !t.get(&format!("/api/v1/items/{rewritten_id}/revisions")).await.body["revisions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let entry_back = t.post(&format!("/api/v1/items/{entry_id}/restore"), json!({})).await;
    assert_eq!(entry_back.status, StatusCode::OK, "{}", entry_back.text);
    assert_eq!(entry_back.body["body_md"], "샘플 일지에 내가 쓴 글");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_event")
        .fetch_one(&t.state.db.r)
        .await
        .unwrap();
    assert_eq!(events, 0);

    // Seeding and clearing again leaves the restored items alone: they are ordinary items now.
    demo_data::seed_demo(&t.state.db, &t.state.cfg).await.unwrap();
    let again = demo_data::clear_demo(&t.state.db).await.unwrap();
    assert_eq!(again.moved_to_trash, 0);
    for id in [id_of(&mine), id_of(&filed), rewritten_id, entry_id] {
        assert_eq!(t.get(&format!("/api/v1/items/{id}")).await.status, StatusCode::OK, "{id}");
    }
    assert_eq!(t.get("/api/v1/items?limit=1000").await.body["items"].as_array().unwrap().len(), 4);
}

/// A database made by migrations 0001 and 0002 only (what a server installed before this
/// change has on disk) is upgraded in place by `Db::open`.
#[tokio::test]
async fn a_database_from_the_first_two_migrations_is_upgraded_in_place() {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let dir = tempfile::tempdir().unwrap();
    let old_migrations = dir.path().join("old-migrations");
    std::fs::create_dir(&old_migrations).unwrap();
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for name in ["0001_init.sql", "0002_title_index.sql"] {
        std::fs::copy(shipped.join(name), old_migrations.join(name)).unwrap();
    }
    let cfg = Config {
        data_dir: dir.path().join("data"),
        ..Config::default()
    };
    std::fs::create_dir(&cfg.data_dir).unwrap();

    // ----- the old database -----------------------------------------------------------
    {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(cfg.db_path())
                    .create_if_missing(true)
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        sqlx::migrate::Migrator::new(old_migrations.as_path())
            .await
            .unwrap()
            .run(&pool)
            .await
            .unwrap();
        let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('item')")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(!cols.iter().any(|c| c == "rendered_tags" || c == "demo_at"));

        let item = "INSERT INTO item (id, kind, title, body_md, source, source_ref, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)";
        // (id, kind, title, source, source_ref, created and updated at)
        type OldRow = (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            Option<&'static str>,
            &'static str,
        );
        let rows: [OldRow; 6] = [
            // A real session entry whose narrative tag the owner renamed to `auth`.
            (
                "REAL1",
                "entry",
                "로그인 잠금",
                "claude_code",
                Some("sess-1#2026-12-09"),
                "2026-12-09T01:13:00.000Z",
            ),
            // Sample data seeded by the old binary at 2026-12-01 09:00:00.
            (
                "DEMO1",
                "entry",
                "샘플 세션",
                "claude_code",
                Some("before-demo-auth#2026-11-30"),
                "2026-12-01T00:00:00.500Z",
            ),
            ("DEMO2", "page", "시작하기 (샘플)", "manual", None, "2026-12-01T00:00:00.100Z"),
            ("DEMO3", "task", "첫 버전 (샘플)", "manual", None, "2026-12-01T00:00:00.300Z"),
            // The owner's own items: one tagged 샘플 a week later, one untagged from the seed minute.
            ("MINE1", "page", "시료 샘플 목록", "manual", None, "2026-12-08T05:00:00.000Z"),
            ("MINE2", "page", "그날 쓴 내 문서", "manual", None, "2026-12-01T00:00:20.000Z"),
        ];
        for (id, kind, title, source, source_ref, at) in rows {
            sqlx::query(item)
                .bind(id)
                .bind(kind)
                .bind(title)
                .bind("본문")
                .bind(source)
                .bind(source_ref)
                .bind(at)
                .execute(&pool)
                .await
                .unwrap();
        }
        for name in ["샘플", "auth"] {
            sqlx::query("INSERT INTO tag (name) VALUES (?1)")
                .bind(name)
                .execute(&pool)
                .await
                .unwrap();
        }
        for (id, tag) in [
            ("REAL1", "auth"),
            ("DEMO1", "샘플"),
            ("DEMO2", "샘플"),
            ("DEMO3", "샘플"),
            ("MINE1", "샘플"),
        ] {
            sqlx::query("INSERT INTO item_tag (item_pk, tag_id) SELECT i.pk, t.id FROM item i, tag t WHERE i.id = ?1 AND t.name = ?2")
                .bind(id)
                .bind(tag)
                .execute(&pool)
                .await
                .unwrap();
        }
        for ev in session_events().as_array().unwrap() {
            sqlx::query("INSERT INTO session_event (id, session_id, ts, kind, payload, received_at) VALUES (?1, 'sess-1', ?2, ?3, ?4, ?2)")
                .bind(ev["id"].as_str().unwrap())
                .bind(workspace_core::time::normalize_ts(ev["ts"].as_str().unwrap()).unwrap())
                .bind(ev["kind"].as_str().unwrap())
                .bind(ev["payload"].to_string())
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO session_event (id, session_id, ts, kind, payload, received_at) VALUES ('D1', 'before-demo-auth', '2026-11-30T01:00:00.000Z', 'prompt', '{\"text\":\"샘플\"}', '2026-12-01T00:00:00.500Z'), ('BAD', 'sess-1', '2026-12-09T01:14:00.000Z', 'narrative', 'not json', '2026-12-09T01:14:00.000Z')")
            .execute(&pool)
            .await
            .unwrap();
        // A task in progress, last touched at its creation.
        sqlx::query("UPDATE item SET status = 'doing' WHERE id = 'DEMO3'")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    // ----- upgrade ----------------------------------------------------------------------
    let db = Db::open(&cfg.db_path()).await.unwrap();
    let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
        .fetch_all(&db.r)
        .await
        .unwrap();
    assert_eq!(applied, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    // A task's status became its board state; nothing else is on the board.
    let board: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, work_state, work_state_at FROM item WHERE work_state IS NOT NULL OR work_state_at IS NOT NULL")
            .fetch_all(&db.r)
            .await
            .unwrap();
    assert_eq!(
        board,
        vec![(
            "DEMO3".to_string(),
            Some("doing".to_string()),
            Some("2026-12-01T00:00:00.300Z".to_string())
        )]
    );
    let state: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as("SELECT id, rendered_tags, demo_at FROM item ORDER BY id")
        .fetch_all(&db.r)
        .await
        .unwrap();
    let of = |id: &str| state.iter().find(|r| r.0 == id).unwrap().clone();
    // Sample rows of the old seed are stamped; the owner's rows are not.
    assert_eq!(of("DEMO1").2.as_deref(), Some("2026-12-01T00:00:00.500Z"));
    assert_eq!(of("DEMO2").2.as_deref(), Some("2026-12-01T00:00:00.100Z"));
    assert_eq!(of("DEMO3").2.as_deref(), Some("2026-12-01T00:00:00.300Z"));
    assert_eq!(of("MINE1").2, None);
    assert_eq!(of("MINE2").2, None);
    assert_eq!(of("REAL1").2, None);
    // The tag the narrative named counts as already added to the real entry.
    assert_eq!(of("REAL1").1.as_deref(), Some(r#"["인증"]"#));
    assert_eq!(of("DEMO1").1.as_deref(), Some("[]"));
    assert_eq!(of("MINE1").1, None);

    // The renamed tag stays renamed when the session is folded again.
    let cfg = Arc::new(cfg);
    reindex::reindex(&db, &cfg).await.unwrap();
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM item i JOIN item_tag it ON it.item_pk = i.pk JOIN tag t ON t.id = it.tag_id WHERE i.id = 'REAL1'",
    )
    .fetch_all(&db.r)
    .await
    .unwrap();
    assert_eq!(tags, vec!["auth"]);

    // clear-demo removes the old sample rows and their events, and nothing of the owner's.
    let report = demo_data::clear_demo(&db).await.unwrap();
    assert_eq!((report.removed, report.moved_to_trash), (3, 0));
    let left: Vec<String> = sqlx::query_scalar("SELECT id FROM item ORDER BY id")
        .fetch_all(&db.r)
        .await
        .unwrap();
    assert_eq!(left, vec!["MINE1", "MINE2", "REAL1"]);
    let demo_events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_event WHERE session_id = 'before-demo-auth'")
        .fetch_one(&db.r)
        .await
        .unwrap();
    assert_eq!(demo_events, 0);
    let real_events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_event WHERE session_id = 'sess-1'")
        .fetch_one(&db.r)
        .await
        .unwrap();
    assert_eq!(real_events, 8);
    db.close().await;

    // Opening it again changes nothing (the migrations are recorded).
    let db = Db::open(&cfg.db_path()).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item").fetch_one(&db.r).await.unwrap();
    assert_eq!(n, 3);
    db.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_data_directory_and_database_files_are_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: dir.path().join("fresh").join("data"),
        ..Config::default()
    };
    let db = Db::open(&cfg.db_path()).await.unwrap();
    sqlx::query("INSERT INTO tag (name) VALUES ('x')").execute(&db.w).await.unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&cfg.data_dir), 0o700);
    assert_eq!(mode(&cfg.db_path()), 0o600);
    let mut checked = 0;
    for suffix in ["-wal", "-shm"] {
        let mut name = cfg.db_path().into_os_string();
        name.push(suffix);
        let path = std::path::PathBuf::from(name);
        if path.exists() {
            assert_eq!(mode(&path), 0o600, "{}", path.display());
            checked += 1;
        }
    }
    assert_eq!(checked, 2, "WAL mode keeps both files while the database is open");
    db.close().await;

    // A database file left world-readable by an older version is tightened on open.
    std::fs::set_permissions(cfg.db_path(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let db = Db::open(&cfg.db_path()).await.unwrap();
    assert_eq!(mode(&cfg.db_path()), 0o600);
    db.close().await;
}

#[tokio::test]
async fn a_hidden_project_leaves_the_other_views_and_comes_back() {
    let t = TestApp::new().await;
    t.ingest("sess-h1", plain_session("h1", "2026-12-07", "shop-api")).await;
    t.ingest("sess-h2", plain_session("h2", "2026-12-07", "scratch-x")).await;
    t.create(json!({"kind": "task", "title": "숨길 할 일", "project": "scratch-x", "status": "doing"}))
        .await;
    t.create(json!({"kind": "task", "title": "보일 할 일", "project": "shop-api", "status": "doing"}))
        .await;

    let hide = t
        .send(Method::PUT, "/api/v1/projects/scratch-x/hidden", Some(json!({"hidden": true})), Auth::Cookie, &[])
        .await;
    assert_eq!(hide.status, StatusCode::OK, "{}", hide.text);
    assert_eq!(hide.body["project"]["hidden"], true);

    // The list still has it (marked), so it can be shown again; its own page still opens.
    let list = t.get("/api/v1/projects").await;
    assert_eq!(project(&list.body, "scratch-x")["hidden"], true);
    assert_eq!(project(&list.body, "shop-api")["hidden"], false);
    assert_eq!(t.get("/api/v1/projects/scratch-x").await.status, StatusCode::OK);

    let day = t.get("/api/v1/journal/2026-12-07").await;
    let projects: Vec<&str> = day.body["entries"].as_array().unwrap().iter().filter_map(|e| e["project"].as_str()).collect();
    assert_eq!(projects, ["shop-api"], "{}", day.text);
    let range = t.get("/api/v1/journal?from=2026-12-01&to=2026-12-10").await;
    assert_eq!(range.body["days"][0]["entry_count"], 1, "{}", range.text);
    assert_eq!(range.body["days"][0]["projects"], json!(["shop-api"]));

    let board = t.get("/api/v1/board").await;
    assert_eq!(board.body["projects"], json!(["shop-api"]), "{}", board.text);
    assert_eq!(board.body["columns"]["doing"].as_array().unwrap().len(), 1);
    // Asked for by name, it is still there.
    let own = t.get("/api/v1/board?project=scratch-x").await;
    assert_eq!(own.body["columns"]["doing"].as_array().unwrap().len(), 1, "{}", own.text);

    let gantt = t.get("/api/v1/gantt").await;
    assert_eq!(gantt.body["tasks"].as_array().unwrap().len(), 1, "{}", gantt.text);
    let timeline = t.get("/api/v1/timeline?from=2026-12-07T00:00:00Z&to=2026-12-08T00:00:00Z").await;
    assert!(timeline.body["events"].as_array().unwrap().iter().all(|e| e["project"] == "shop-api"), "{}", timeline.text);
    let found = t.get("/api/v1/search?q=%ED%95%A0%20%EC%9D%BC").await;
    let titles: Vec<&str> = found.body["results"].as_array().unwrap().iter().filter_map(|r| r["item"]["title"].as_str()).collect();
    assert_eq!(titles, ["보일 할 일"], "{}", found.text);

    // Renamed, it stays hidden.
    let renamed = t
        .send(Method::POST, "/api/v1/projects/scratch-x/rename", Some(json!({"to": "실험"})), Auth::Cookie, &[])
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(renamed.body["project"]["hidden"], true);

    let show = t
        .send(Method::PUT, "/api/v1/projects/%EC%8B%A4%ED%97%98/hidden", Some(json!({"hidden": false})), Auth::Cookie, &[])
        .await;
    assert_eq!(show.status, StatusCode::OK, "{}", show.text);
    assert_eq!(t.get("/api/v1/board").await.body["columns"]["doing"].as_array().unwrap().len(), 2);
    let none = t
        .send(Method::PUT, "/api/v1/projects/~none/hidden", Some(json!({"hidden": true})), Auth::Cookie, &[])
        .await;
    assert_eq!(none.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", none.text);
}

#[tokio::test]
async fn sessions_and_documents_get_numbers() {
    let t = TestApp::new().await;
    t.ingest("sess-n1", plain_session("n1", "2026-12-07", "shop-api")).await;
    t.ingest("sess-n2", plain_session("n2", "2026-12-08", "shop-api")).await;
    // More events for the first session do not change its number.
    t.ingest(
        "sess-n1",
        json!([{"id": "n1x", "ts": "2026-12-07T02:03:30Z", "kind": "prompt", "payload": {"text": "하나 더"}}]),
    )
    .await;
    let day1 = t.get("/api/v1/journal/2026-12-07").await;
    assert_eq!(day1.body["entries"][0]["props"]["code"], "CC-1", "{}", day1.text);
    let day2 = t.get("/api/v1/journal/2026-12-08").await;
    assert_eq!(day2.body["entries"][0]["props"]["code"], "CC-2");
    let by_code = t.get("/api/v1/items?code=CC-2&lite=1").await;
    assert_eq!(by_code.body["items"].as_array().unwrap().len(), 1, "{}", by_code.text);

    // Documents: the top one names the prefix, the ones below continue it.
    let root = t.create(json!({"kind": "page", "title": "여행 계획", "props": {"code": " TRIP "}})).await;
    let root_id = root["id"].as_str().unwrap().to_string();
    assert_eq!(root["props"]["code"], "TRIP");
    let a = t.create(json!({"kind": "page", "title": "이벤트", "parent_id": root_id})).await;
    let b = t.create(json!({"kind": "page", "title": "CMS", "parent_id": root_id})).await;
    assert_eq!((&a["props"]["code"], &b["props"]["code"]), (&json!("TRIP-1"), &json!("TRIP-2")));
    let a_id = a["id"].as_str().unwrap().to_string();
    let b_id = b["id"].as_str().unwrap().to_string();
    let deep = t.create(json!({"kind": "page", "title": "화재", "parent_id": a_id})).await;
    assert_eq!(deep["props"]["code"], "TRIP-1-1");
    let deep_id = deep["id"].as_str().unwrap().to_string();
    let code = |v: &Value| v["props"]["code"].clone();
    let get = |id: String| format!("/api/v1/items/{id}");

    // A child cannot be given a number of its own, and other props do not drop it.
    let p = t.send(Method::PATCH, &get(a_id.clone()), Some(json!({"props": {"code": "X", "note": 1}})), Auth::Cookie, &[]).await;
    assert_eq!(p.status, StatusCode::OK, "{}", p.text);
    assert_eq!(p.body["props"], json!({"code": "TRIP-1", "note": 1}));

    // A new prefix runs through the tree; the numbers stay.
    let p = t.send(Method::PATCH, &get(root_id.clone()), Some(json!({"props": {"code": "RB"}})), Auth::Cookie, &[]).await;
    assert_eq!(code(&p.body), "RB", "{}", p.text);
    assert_eq!(code(&t.get(&get(a_id.clone())).await.body["item"]), "RB-1");
    assert_eq!(code(&t.get(&get(deep_id.clone())).await.body["item"]), "RB-1-1");

    // Moved under another document, it continues that one.
    let p = t.send(Method::PATCH, &get(deep_id.clone()), Some(json!({"parent_id": b_id})), Auth::Cookie, &[]).await;
    assert_eq!(code(&p.body), "RB-2-1", "{}", p.text);

    // A word of its own takes the place of the number, and runs on below; a bare number is refused.
    let p = t.send(Method::PATCH, &get(b_id.clone()), Some(json!({"props": {"code_tag": "설계 문서"}})), Auth::Cookie, &[]).await;
    assert_eq!(code(&p.body), "RB-설계-문서", "{}", p.text);
    assert_eq!(code(&t.get(&get(deep_id.clone())).await.body["item"]), "RB-설계-문서-1");
    let bad = t.send(Method::PATCH, &get(b_id.clone()), Some(json!({"props": {"code_tag": "7"}})), Auth::Cookie, &[]).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Other props keep the word; null takes it away and the number comes back.
    let p = t.send(Method::PATCH, &get(b_id.clone()), Some(json!({"props": {"note": 2}})), Auth::Cookie, &[]).await;
    assert_eq!(code(&p.body), "RB-설계-문서", "{}", p.text);
    let p = t.send(Method::PATCH, &get(b_id.clone()), Some(json!({"props": {"code_tag": null}})), Auth::Cookie, &[]).await;
    assert_eq!(code(&p.body), "RB-2", "{}", p.text);
    assert!(p.body["props"].get("code_tag").is_none());
    assert_eq!(code(&t.get(&get(deep_id.clone())).await.body["item"]), "RB-2-1");

    // Without a prefix on top, nothing below has a number.
    t.send(Method::PATCH, &get(root_id.clone()), Some(json!({"props": {"code": null}})), Auth::Cookie, &[]).await;
    assert!(t.get(&get(deep_id.clone())).await.body["item"]["props"].get("code").is_none());
    assert!(t.get(&get(a_id.clone())).await.body["item"]["props"].get("code").is_none());

    // A document that mentions a session by its number is linked to it.
    let doc = t.create(json!({"kind": "page", "title": "회고", "body_md": "관련 기록: [[CC-2|CC-2 정렬]]"})).await;
    let detail = t.get(&get(doc["id"].as_str().unwrap().to_string())).await;
    assert_eq!(detail.body["links_out"][0]["rel"], "mentions", "{}", detail.text);
}

#[tokio::test]
async fn files_are_stored_served_in_ranges_and_kept_behind_the_login() {
    let t = TestApp::new().await;
    let upload = |name: &str, bytes: Vec<u8>| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/files?name={name}"))
            .header("host", HOST)
            .header("cookie", &t.cookie)
            .header("origin", format!("http://{HOST}"))
            .body(Body::from(bytes))
            .unwrap()
    };
    let data: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
    let resp = t.app.clone().oneshot(upload("%EB%B0%9C%ED%91%9C.mp4", data.clone())).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let made: Value = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(made["name"], "발표.mp4");
    assert_eq!(made["size"], 100_000);
    let url = made["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("/files/") && url.ends_with(".mp4"), "{url}");

    let get = |range: Option<&str>, cookie: bool| {
        let mut req = Request::builder().uri(&url).header("host", HOST);
        if cookie {
            req = req.header("cookie", &t.cookie);
        }
        if let Some(r) = range {
            req = req.header("range", r);
        }
        req.body(Body::empty()).unwrap()
    };
    assert_eq!(t.app.clone().oneshot(get(None, false)).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let whole = t.app.clone().oneshot(get(None, true)).await.unwrap();
    assert_eq!(whole.status(), StatusCode::OK);
    assert_eq!(whole.headers()["content-type"], "video/mp4");
    assert_eq!(whole.headers()["x-frame-options"], "SAMEORIGIN");
    assert!(whole.headers()["content-disposition"].to_str().unwrap().starts_with("inline"));
    assert_eq!(whole.into_body().collect().await.unwrap().to_bytes().to_vec(), data);
    let part = t.app.clone().oneshot(get(Some("bytes=1000-1999"), true)).await.unwrap();
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.headers()["content-range"], "bytes 1000-1999/100000");
    assert_eq!(part.into_body().collect().await.unwrap().to_bytes().to_vec(), data[1000..2000].to_vec());
    let bad = t.app.clone().oneshot(get(Some("bytes=200000-"), true)).await.unwrap();
    assert_eq!(bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // Something a browser could run is only ever downloaded.
    let resp = t.app.clone().oneshot(upload("x.html", b"<script>1</script>".to_vec())).await.unwrap();
    let made: Value = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let page = t.get(made["url"].as_str().unwrap()).await;
    assert_eq!(page.headers["content-type"], "application/octet-stream");
    assert!(page.headers["content-disposition"].to_str().unwrap().starts_with("attachment"));

    // Without LibreOffice an office document has no preview, and says so.
    let resp = t.app.clone().oneshot(upload("a.pptx", b"not really".to_vec())).await.unwrap();
    let made: Value = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(made["previewable"], true);
    let id = made["id"].as_str().unwrap();
    let preview = t.get(&format!("/files/{id}/preview")).await;
    assert!(matches!(preview.status, StatusCode::NOT_IMPLEMENTED | StatusCode::OK), "{}", preview.text);
    let empty = t.app.clone().oneshot(upload("e.txt", Vec::new())).await.unwrap();
    assert_eq!(empty.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.get("/files/01ARZ3NDEKTSV4RRFFQ69G5FAV/none.png").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_image_can_be_named_as_an_icon() {
    let t = TestApp::new().await;
    let upload = |name: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/files?name={name}"))
            .header("host", HOST)
            .header("cookie", &t.cookie)
            .header("origin", format!("http://{HOST}"))
            .body(Body::from(b"img".to_vec()))
            .unwrap()
    };
    let made = |resp: axum::response::Response| async move {
        serde_json::from_slice::<Value>(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
    };
    let logo = made(t.app.clone().oneshot(upload("logo.png")).await.unwrap()).await;
    let doc = made(t.app.clone().oneshot(upload("a.pptx")).await.unwrap()).await;

    let p = t.send(Method::PUT, "/api/v1/icons/%EC%9A%B0%EB%A6%AC%ED%9A%8C%EC%82%AC", Some(json!({"file_id": logo["id"]})), Auth::Cookie, &[]).await;
    assert_eq!(p.status, StatusCode::OK, "{}", p.text);
    assert_eq!(p.body["icon"]["name"], "우리회사");
    assert_eq!(p.body["icon"]["url"], logo["url"]);
    // Only an image, only a name that can be typed after a colon.
    let bad = t.send(Method::PUT, "/api/v1/icons/doc", Some(json!({"file_id": doc["id"]})), Auth::Cookie, &[]).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad = t.send(Method::PUT, "/api/v1/icons/a%20b", Some(json!({"file_id": logo["id"]})), Auth::Cookie, &[]).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);

    let list = t.get("/api/v1/icons").await;
    assert_eq!(list.body["icons"], json!([{"name": "우리회사", "url": logo["url"]}]));
    let gone = t.send(Method::DELETE, "/api/v1/icons/%EC%9A%B0%EB%A6%AC%ED%9A%8C%EC%82%AC", None, Auth::Cookie, &[]).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert_eq!(t.get("/api/v1/icons").await.body["icons"], json!([]));
}

#[tokio::test]
async fn the_desktop_app_and_its_update_list_are_handed_out_without_a_login() {
    use workspace_server::app_updates;
    let t = TestApp::new().await;
    let get = |path: &str| Request::builder().uri(path).header("host", HOST).body(Body::empty()).unwrap();
    // nothing published yet
    assert_eq!(t.app.clone().oneshot(get("/app/latest.json")).await.unwrap().status(), StatusCode::NOT_FOUND);

    let exe = t.state.cfg.data_dir.join("build.exe");
    std::fs::write(&exe, b"MZ program bytes").unwrap();
    let made = app_updates::publish(&t.state.cfg, &exe, "0.2.0", None, "2026-12-11T00:00:00Z".into()).unwrap();

    let resp = t.app.clone().oneshot(get("/app/latest.json")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let list: Value = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(list["version"], "0.2.0");
    assert_eq!(list["file"], made.file);

    for name in [made.file.as_str(), "worktrail-app.exe"] {
        let resp = t.app.clone().oneshot(get(&format!("/app/{name}"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{name}");
        assert!(resp.headers()["content-disposition"].to_str().unwrap().contains(name));
        assert_eq!(&resp.into_body().collect().await.unwrap().to_bytes()[..], b"MZ program bytes");
    }
    // the signing key and anything that is not a program stay out of reach
    for path in ["/app/app-signing.key", "/app/..%2Fapp-signing.key", "/app/latest.json.tmp", "/app/none.exe"] {
        let status = t.app.clone().oneshot(get(path)).await.unwrap().status();
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn the_gantt_also_lists_what_is_on_the_board() {
    let t = TestApp::new().await;
    let task = t.create(json!({"kind": "task", "title": "태스크"})).await;
    let page = t
        .create(json!({"kind": "page", "title": "설계 문서", "work_state": "doing", "start_at": "2026-12-01T00:00:00Z", "end_at": "2026-12-05T00:00:00Z"}))
        .await;
    // a document that is not on the board stays out
    t.create(json!({"kind": "page", "title": "그냥 문서", "start_at": "2026-12-01T00:00:00Z"})).await;
    let g = t.get("/api/v1/gantt").await;
    let tasks = g.body["tasks"].as_array().unwrap();
    let mut seen: Vec<(String, String)> =
        tasks.iter().map(|x| (x["kind"].as_str().unwrap().to_string(), x["id"].as_str().unwrap().to_string())).collect();
    seen.sort();
    assert_eq!(seen, vec![("page".to_string(), id_of(&page)), ("task".to_string(), id_of(&task))]);
    let p = tasks.iter().find(|x| x["kind"] == "page").unwrap();
    assert_eq!(p["work_state"], "doing");
    assert_eq!(p["start_at"], "2026-12-01T00:00:00.000Z");
    assert!(p["code"].is_string() || p["code"].is_null());
}

#[tokio::test]
async fn today_gathers_deadlines_work_under_way_and_open_boxes() {
    let t = TestApp::new().await;
    let past = fmt_ts(now_ms() - 3 * 86_400_000);
    let later = fmt_ts(now_ms() + 3 * 86_400_000);
    let mk = |title: &'static str, extra: Value| {
        let t = &t;
        async move {
            let mut body = json!({"kind": "page", "title": title, "start_at": fmt_ts(now_ms() - 9 * 86_400_000)});
            for (k, v) in extra.as_object().unwrap() {
                body[k] = v.clone();
            }
            id_of(&t.create(body).await)
        }
    };
    mk("늦은 기획", json!({"work_state": "planning", "end_at": past})).await;
    mk("끝낸 일", json!({"work_state": "done", "end_at": past, "body_md": "- [ ] 끝낸 문서의 것"})).await;
    mk("상태 없는 지난 문서", json!({"end_at": past})).await;
    mk("기한 없는 일", json!({"work_state": "doing"})).await;
    mk("기한 있는 일", json!({"work_state": "doing", "end_at": later})).await;
    t.create(json!({"kind": "entry", "title": "진행 중인 기록", "work_state": "doing", "start_at": past, "end_at": past})).await;
    mk("대기", json!({"work_state": "todo"})).await;
    let list = mk("목록", json!({"body_md": "글\n\n- [ ] 하나\n  - [ ] 둘\n- [x] 셋"})).await;

    let titles = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap().to_string()).collect() };
    let r = t.get("/api/v1/today").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(titles(&r.body["overdue"]), ["늦은 기획"]);
    assert_eq!(titles(&r.body["doing"]), ["기한 있는 일", "기한 없는 일", "진행 중인 기록"]);
    assert_eq!(r.body["waiting"], json!({"planning": 0, "todo": 1}));
    let todos = r.body["todos"].as_array().unwrap();
    assert_eq!(todos.len(), 1, "{todos:?}");
    assert_eq!(todos[0]["item"]["id"], json!(list));
    assert!(todos[0]["item"].get("body_md").is_none());
    assert_eq!(todos[0]["done"], json!(1));
    assert_eq!(todos[0]["open"], json!([{"line": 2, "depth": 0, "text": "하나"}, {"line": 3, "depth": 1, "text": "둘"}]));

    // Ticking is an edit with a revision, and can be taken back.
    let path = format!("/api/v1/items/{list}/check");
    let r = t.post(&path, json!({"line": 3, "text": "둘", "checked": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["body_md"], json!("글\n\n- [ ] 하나\n  - [x] 둘\n- [x] 셋"));
    let revs = t.get(&format!("/api/v1/items/{list}/revisions")).await;
    assert_eq!(revs.body["revisions"].as_array().unwrap().len(), 1);
    let r = t.post(&path, json!({"line": 3, "text": "둘", "checked": false})).await;
    assert_eq!(r.body["body_md"], json!("글\n\n- [ ] 하나\n  - [ ] 둘\n- [x] 셋"));
    // A box that is not there any more is a conflict, never a guess.
    let r = t.post(&path, json!({"line": 3, "text": "다른 글", "checked": true})).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(t.post("/api/v1/items/01NOPE/check", json!({"line": 0, "text": "x", "checked": true})).await.status, StatusCode::NOT_FOUND);
}
