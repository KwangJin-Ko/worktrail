//! Static files and SPA fallback.
//!
//! Files come from `KJKO_WEB_DIR` when set, otherwise from the copy of `web/dist` embedded
//! at compile time (see `build.rs`). Anything that is not a file gets `index.html` so the
//! client-side router can handle it. Unknown `/api/...` paths get a JSON 404 instead.

use crate::error::ApiError;
use crate::router::AppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use std::path::{Component, Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/embedded_web.rs"));

const FALLBACK_HTML: &str = r#"<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>kjko's workspace</title>
<style>
  body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 4rem auto; padding: 0 1rem; line-height: 1.6; color: #222; }
  code { background: #f1f1f1; padding: 0.1rem 0.3rem; border-radius: 3px; }
</style>
</head>
<body>
<h1>kjko's workspace 서버가 실행 중입니다</h1>
<p>화면(UI)이 아직 빌드되지 않아 이 대체 페이지가 보입니다.</p>
<p><code>web</code> 폴더에서 <code>npm install &amp;&amp; npm run build</code> 를 실행한 뒤 서버를 다시 빌드하거나,
환경 변수 <code>KJKO_WEB_DIR</code> 에 빌드된 폴더(<code>web/dist</code>)를 지정해 서버를 다시 시작하세요.</p>
<p>API는 <code>/api/v1</code> 아래에서 동작합니다.</p>
</body>
</html>
"#;

/// Number of embedded UI files (0 when the UI was not built at compile time).
pub fn embedded_count() -> usize {
    EMBEDDED.len()
}

fn embedded(path: &str) -> Option<(&'static [u8], &'static str)> {
    EMBEDDED
        .binary_search_by(|(p, _, _)| (*p).cmp(path))
        .ok()
        .map(|i| (EMBEDDED[i].1, EMBEDDED[i].2))
}

/// Content type by file extension. Covers what a Vite build produces.
pub fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

/// Vite puts content-hashed files under `assets/`; they can be cached forever. Everything
/// else is revalidated; `index.html` must never be served stale after an upgrade.
fn cache_control(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else if path.ends_with(".html") {
        "no-cache"
    } else {
        "public, max-age=3600"
    }
}

fn respond(path: &str, bytes: Body, etag: &str, headers: &HeaderMap, status: StatusCode) -> Response {
    let mut resp = Response::new(bytes);
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(content_type(path)));
    h.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control(path)));
    if let Ok(v) = HeaderValue::from_str(etag) {
        h.insert(ETAG, v);
    }
    let matches = headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|t| t.trim().trim_start_matches("W/") == etag))
        .unwrap_or(false);
    if matches && status == StatusCode::OK {
        *resp.status_mut() = StatusCode::NOT_MODIFIED;
        *resp.body_mut() = Body::empty();
    }
    resp
}

/// Join a request path onto the web directory, refusing anything that could escape it.
fn safe_join(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(dir.join(rel))
}

async fn read_disk(dir: &Path, rel: &str) -> Option<(Vec<u8>, String)> {
    let path = safe_join(dir, rel)?;
    let meta = tokio::fs::metadata(&path).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = tokio::fs::read(&path).await.ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some((bytes, format!("\"{:x}-{:x}\"", mtime, meta.len())))
}

/// Fallback handler for everything outside `/api/v1`.
pub async fn serve(State(state): State<AppState>, method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let raw = uri.path();
    if raw == "/api" || raw.starts_with("/api/") {
        return ApiError::NotFound.into_response();
    }
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let decoded = percent_decode(raw.trim_start_matches('/'));
    let rel = if decoded.is_empty() { "index.html" } else { decoded.as_str() };

    if let Some(dir) = &state.cfg.web_dir {
        if let Some((bytes, etag)) = read_disk(dir, rel).await {
            return respond(rel, Body::from(bytes), &etag, &headers, StatusCode::OK);
        }
        if let Some((bytes, etag)) = read_disk(dir, "index.html").await {
            return spa_or_missing(rel, Body::from(bytes), &etag, &headers);
        }
        return respond("index.html", Body::from(FALLBACK_HTML), "\"fallback\"", &headers, StatusCode::OK);
    }

    if let Some((bytes, etag)) = embedded(rel) {
        return respond(rel, Body::from(bytes), etag, &headers, StatusCode::OK);
    }
    match embedded("index.html") {
        Some((bytes, etag)) => spa_or_missing(rel, Body::from(bytes), etag, &headers),
        None => respond("index.html", Body::from(FALLBACK_HTML), "\"fallback\"", &headers, StatusCode::OK),
    }
}

/// A missing file under `assets/` (or anything with a file extension) is a real 404: sending
/// `index.html` for a stale script URL would only produce a confusing syntax error.
fn spa_or_missing(rel: &str, index: Body, etag: &str, headers: &HeaderMap) -> Response {
    let last = rel.rsplit('/').next().unwrap_or("");
    if rel.starts_with("assets/") || last.contains('.') {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    respond("index.html", index, etag, headers, StatusCode::OK)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_and_cache_rules() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("assets/index-BxY12.js"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("assets/app.CSS"), "text/css; charset=utf-8");
        assert_eq!(content_type("font.woff2"), "font/woff2");
        assert_eq!(content_type("noext"), "application/octet-stream");
        assert_eq!(cache_control("assets/index-BxY12.js"), "public, max-age=31536000, immutable");
        assert_eq!(cache_control("index.html"), "no-cache");
        assert_eq!(cache_control("favicon.svg"), "public, max-age=3600");
    }

    #[test]
    fn paths_cannot_escape_the_web_dir() {
        let dir = Path::new("/srv/web");
        assert_eq!(safe_join(dir, "assets/a.js"), Some(PathBuf::from("/srv/web/assets/a.js")));
        assert_eq!(safe_join(dir, "../secret"), None);
        assert_eq!(safe_join(dir, "a/../../secret"), None);
        assert_eq!(safe_join(dir, "/etc/passwd"), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%ED%9A%8C%EC%9D%98"), "회의");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("..%2f..%2fsecret"), "../../secret");
    }
}
