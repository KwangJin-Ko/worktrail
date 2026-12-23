//! Router, shared state and small HTTP helpers.

use crate::config::Config;
use crate::db::Db;
use crate::error::ApiError;
use crate::{
    app_updates, auth, board, capture_policy, files, hook_ingest, ingest, items, journal_timeline_gantt, links_tags, mcp_http, projects, search,
    session_narrative, static_files, today, transcript_import,
};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, FromRequest, Request};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::de::DeserializeOwned;
use std::hash::Hasher;
use std::sync::Arc;
use tower_http::compression::CompressionLayer;
use tower_layer::Layer;

/// The largest request body the API and the MCP endpoint read (axum's default is 2 MB).
const API_BODY_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub db: Db,
    /// Sessions whose hook events were dropped lately (see `capture_policy`).
    pub dropped: Arc<capture_policy::DroppedSessions>,
}

impl AppState {
    pub fn new(cfg: Config, db: Db) -> AppState {
        AppState {
            cfg: Arc::new(cfg),
            db,
            dropped: Arc::default(),
        }
    }
}

/// JSON body extractor whose rejection is an [`ApiError`] (so clients always get the
/// contract's error shape instead of a plain-text message).
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(v)) => Ok(ApiJson(v)),
            Err(rej) => Err(ApiError::BadRequest(rej.body_text())),
        }
    }
}

/// Serialise a value as a JSON response. Unlike `axum::Json` it never panics and reports a
/// serialisation failure as `500 internal`.
pub fn json_response<T: serde::Serialize>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            let mut resp = Response::new(Body::from(bytes));
            *resp.status_mut() = status;
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            resp
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn api_not_found() -> ApiError {
    ApiError::NotFound
}

/// Conditional GET for API responses: adds a weak ETag and answers `304` when the client
/// already has the same body. Saves transfer over a slow link; the query still runs.
async fn api_etag(req: Request, next: Next) -> Response {
    if req.method() != Method::GET {
        return next.run(req).await;
    }
    let if_none_match = req.headers().get(IF_NONE_MATCH).cloned();
    let resp = next.run(req).await;
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return ApiError::Internal(e.to_string()).into_response(),
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(&bytes);
    let tag = format!("W/\"{:016x}\"", hasher.finish());
    let tag_value = HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("W/\"0\""));
    parts.headers.insert(ETAG, tag_value);
    parts.headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    if if_none_match
        .as_ref()
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|t| t.trim() == tag))
        .unwrap_or(false)
    {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(CONTENT_TYPE);
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// Headers every response carries. They cost nothing and close the cheap attacks: no MIME
/// sniffing, no framing by another site, no `Referer` leak to other origins. (A full
/// Content-Security-Policy belongs to the hardening stage; the UI has to be tested against it.)
async fn common_headers(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    // A stored file may be shown in a frame of this same site (the PDF preview) and says so itself.
    if !h.contains_key("x-frame-options") {
        h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    }
    h.insert("referrer-policy", HeaderValue::from_static("same-origin"));
    resp
}

/// Build the full application: `/api/v1/*` plus the SPA and its static files.
pub fn build_app(state: AppState) -> Router {
    let protected = Router::new()
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/items", get(items::list_items).post(items::create_item))
        .route(
            "/items/{id}",
            get(items::get_item).patch(items::patch_item).delete(items::delete_item),
        )
        .route("/items/{id}/restore", post(items::restore_item))
        .route("/items/{id}/revisions", get(items::list_revisions))
        .route("/items/{id}/revisions/{rev_id}/restore", post(items::restore_revision))
        .route("/items/{id}/merge-pending", post(items::merge_pending))
        .route("/links", put(links_tags::put_link).delete(links_tags::delete_link))
        .route("/tags", get(links_tags::list_tags))
        .route("/tags/{id}", axum::routing::patch(links_tags::patch_tag))
        .route("/projects", get(projects::list_projects))
        .route("/projects/{name}", get(projects::get_project))
        .route("/projects/{name}/note", put(projects::put_note))
        .route("/projects/{name}/rename", post(projects::rename_project))
        .route("/projects/{name}/hidden", put(projects::put_hidden))
        .route("/journal", get(journal_timeline_gantt::journal_range))
        .route("/journal/{date}", get(journal_timeline_gantt::journal_day))
        .route("/timeline", get(journal_timeline_gantt::timeline))
        .route("/gantt", get(journal_timeline_gantt::gantt))
        .route("/board", get(board::board))
        .route("/today", get(today::today))
        .route("/items/{id}/check", post(today::check))
        .route("/search", get(search::search))
        .route("/ingest/claude-code/sessions/{session_id}/events", post(ingest::ingest))
        .route(
            "/ingest/claude-code/sessions/{session_id}/narrative",
            post(session_narrative::post_narrative),
        )
        // Hook input carries whole file contents for Write and Edit (read, mapped and
        // dropped), so this one route takes more than the 8 MB of the others.
        .route(
            "/ingest/claude-code/hook",
            post(hook_ingest::raw_hook).layer(DefaultBodyLimit::max(hook_ingest::MAX_BODY_BYTES)),
        )
        // The body is the file, read as a stream with its own limit.
        .route("/files", post(files::upload).layer(DefaultBodyLimit::disable()))
        .route("/icons", get(files::list_icons))
        .route("/icons/{name}", put(files::put_icon).delete(files::delete_icon))
        .route("/capture", get(capture_policy::get_capture))
        .route("/capture/policy", put(capture_policy::put_policy))
        .route(
            "/capture/projects/{name}",
            put(capture_policy::put_project).delete(capture_policy::delete_project),
        )
        .fallback(api_not_found)
        // A batch of hook events or a long page can exceed axum's 2 MB default.
        .layer(DefaultBodyLimit::max(API_BODY_LIMIT))
        .layer(middleware::from_fn(api_etag))
        .layer(middleware::from_fn_with_state(state.clone(), auth::require_auth));

    let api = Router::new()
        .route("/auth/login", post(auth::login))
        // Authenticates by itself (API token or upload ticket) and reads its body as a
        // stream with its own limits.
        .route("/ingest/claude-code/transcript", post(transcript_import::import_transcript))
        .merge(protected);

    let routed = Router::new()
        .nest("/api/v1", api)
        // A document's whole body may come in one tool call: the same room as the API gives.
        .route(
            "/mcp",
            post(mcp_http::post)
                .fallback(mcp_http::method_not_allowed)
                .layer(DefaultBodyLimit::max(API_BODY_LIMIT)),
        )
        // Clients probing for OAuth metadata must get "there is none", not the SPA page.
        .route("/.well-known/{*rest}", axum::routing::any(api_not_found))
        .fallback(static_files::serve)
        .layer(CompressionLayer::new())
        // Stored files: behind the login like the API, and outside the compression (a video
        // is asked for in ranges).
        .merge(
            Router::new()
                .route("/files/{id}/preview", get(files::preview))
                .route("/files/{id}/{name}", get(files::get_file))
                .layer(middleware::from_fn_with_state(state.clone(), auth::require_auth)),
        )
        // The desktop app and its update list: asked for before anyone is logged in.
        .route("/app/latest.json", get(app_updates::get_latest))
        .route("/app/{name}", get(app_updates::get_program))
        .layer(middleware::map_response(common_headers))
        .with_state(state);

    // Routing happens inside `routed`, after the path was tidied: a server address entered
    // with a trailing slash gives `//api/v1/...` and `//mcp`.
    Router::new().fallback_service(middleware::map_request(collapse_slashes).layer(routed))
}

/// `//a///b` -> `/a/b` in the request path (the query string is left alone).
async fn collapse_slashes(mut req: Request) -> Request {
    let path = req.uri().path();
    if path.contains("//") {
        let mut tidy = String::with_capacity(path.len());
        for c in path.chars() {
            if !(c == '/' && tidy.ends_with('/')) {
                tidy.push(c);
            }
        }
        if let Some(q) = req.uri().query() {
            tidy.push('?');
            tidy.push_str(q);
        }
        let mut parts = req.uri().clone().into_parts();
        if let Ok(pq) = tidy.parse() {
            parts.path_and_query = Some(pq);
            if let Ok(uri) = axum::http::Uri::from_parts(parts) {
                *req.uri_mut() = uri;
            }
        }
    }
    req
}

/// Run the HTTP server until Ctrl-C or SIGTERM.
pub async fn serve(state: AppState) -> std::io::Result<()> {
    let bind = state.cfg.bind.clone();
    let db = state.db.clone();
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    let ui = match (&state.cfg.web_dir, static_files::embedded_count()) {
        (Some(dir), _) => format!("화면: {} 폴더", dir.display()),
        (None, 0) => "화면: 빌드되지 않음 (대체 페이지 표시)".to_string(),
        (None, n) => format!("화면: 실행 파일에 내장 ({n}개 파일)"),
    };
    eprintln!(
        "worktrail: http://{} 에서 듣는 중 · 데이터 {} · {}",
        listener.local_addr()?,
        state.cfg.data_dir.display(),
        ui
    );
    tokio::spawn(crate::backup::run(state.db.clone(), state.cfg.clone()));
    axum::serve(listener, build_app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    db.close().await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
