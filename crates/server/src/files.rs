//! Files attached to documents: `POST /api/v1/files?name=` stores the request body,
//! `GET /files/{id}/{name}` hands it back (with `Range`, so a video can be scrubbed) and
//! `GET /files/{id}/preview` gives a PDF made from an office document when LibreOffice is
//! on the machine.

use crate::error::{ApiError, ApiResult};
use crate::router::{AppState, json_response};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde_json::json;
use std::path::{Path as FsPath, PathBuf};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, now_ms};

/// Largest file taken (`WORKTRAIL_MAX_UPLOAD_MB` changes it).
pub const DEFAULT_MAX_UPLOAD_MB: u64 = 2048;
const NAME_MAX_CHARS: usize = 200;
const CONVERT_TIMEOUT_SECS: u64 = 180;

pub fn files_dir(state: &AppState) -> PathBuf {
    state.cfg.data_dir.join("files")
}

fn max_upload_bytes() -> u64 {
    std::env::var("WORKTRAIL_MAX_UPLOAD_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_MAX_UPLOAD_MB)
        * 1024
        * 1024
}

/// A file name that is safe to show and to put into a URL path: no folders, no control
/// characters, not empty, not too long.
pub fn clean_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let name: String = nfc_string(base).chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().trim_matches('.').trim();
    if name.is_empty() {
        return "file".to_string();
    }
    if name.chars().count() <= NAME_MAX_CHARS {
        return name.to_string();
    }
    // Keep the extension of a long name.
    let ext = extension(name);
    let keep = NAME_MAX_CHARS.saturating_sub(ext.chars().count() + 1);
    let stem: String = name.chars().take(keep).collect();
    if ext.is_empty() { stem } else { format!("{stem}.{ext}") }
}

/// Lower-case extension without the dot (`""` when there is none).
pub fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

/// The content type a file is served with, and whether the browser may show it in place.
/// Anything a browser could run (HTML, SVG, scripts) is only ever downloaded.
pub fn content_type(name: &str) -> (&'static str, bool) {
    match extension(name).as_str() {
        "png" => ("image/png", true),
        "jpg" | "jpeg" => ("image/jpeg", true),
        "gif" => ("image/gif", true),
        "webp" => ("image/webp", true),
        "avif" => ("image/avif", true),
        "bmp" => ("image/bmp", true),
        "mp4" | "m4v" => ("video/mp4", true),
        "webm" => ("video/webm", true),
        "mov" => ("video/quicktime", true),
        "mkv" => ("video/x-matroska", true),
        "mp3" => ("audio/mpeg", true),
        "m4a" => ("audio/mp4", true),
        "wav" => ("audio/wav", true),
        "ogg" => ("audio/ogg", true),
        "pdf" => ("application/pdf", true),
        "txt" | "md" | "log" | "csv" | "json" | "yaml" | "yml" | "toml" | "ini" | "conf" => ("text/plain; charset=utf-8", true),
        _ => ("application/octet-stream", false),
    }
}

/// Office formats LibreOffice turns into a PDF for the preview.
pub fn convertible(name: &str) -> bool {
    matches!(
        extension(name).as_str(),
        "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "hwp" | "hwpx" | "odt" | "odp" | "ods" | "rtf"
    )
}

fn valid_id(id: &str) -> bool {
    id.len() == 26 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

#[derive(serde::Deserialize)]
pub struct UploadParams {
    name: Option<String>,
}

/// `POST /api/v1/files?name=<file name>`: the body is the file.
pub async fn upload(State(state): State<AppState>, Query(p): Query<UploadParams>, body: Body) -> ApiResult<Response> {
    let name = clean_name(p.name.as_deref().unwrap_or(""));
    let dir = files_dir(&state);
    tokio::fs::create_dir_all(&dir).await.map_err(internal)?;
    let id = ulid::Ulid::generate().to_string();
    let tmp = dir.join(format!("{id}.part"));
    let limit = max_upload_bytes();

    let written = async {
        let mut file = tokio::fs::File::create(&tmp).await.map_err(internal)?;
        let mut body = body;
        let mut size: u64 = 0;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| ApiError::bad_request(format!("파일을 다 받지 못했습니다: {e}")))?;
            if let Ok(data) = frame.into_data() {
                size += data.len() as u64;
                if size > limit {
                    return Err(ApiError::TooLarge(format!("파일은 {} MB 까지 올릴 수 있습니다.", limit / 1024 / 1024)));
                }
                file.write_all(&data).await.map_err(internal)?;
            }
        }
        file.flush().await.map_err(internal)?;
        Ok(size)
    }
    .await;
    let size = match written {
        Ok(0) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::validation("빈 파일은 올릴 수 없습니다."));
        }
        Ok(size) => size,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    };
    tokio::fs::rename(&tmp, dir.join(&id)).await.map_err(internal)?;
    sqlx::query("INSERT INTO file (id, name, size, created_at) VALUES (?1, ?2, ?3, ?4)")
        .bind(&id)
        .bind(&name)
        .bind(size as i64)
        .bind(fmt_ts(now_ms()))
        .execute(&state.db.w)
        .await?;
    Ok(json_response(
        StatusCode::CREATED,
        &json!({"id": id, "name": name, "size": size, "url": file_url(&id, &name), "previewable": convertible(&name)}),
    ))
}

/// `/files/<id>/<name>` with the name percent-encoded.
pub fn file_url(id: &str, name: &str) -> String {
    let mut out = format!("/files/{id}/");
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn internal(e: std::io::Error) -> ApiError {
    ApiError::Internal(e.to_string())
}

async fn stored_name(state: &AppState, id: &str) -> ApiResult<String> {
    if !valid_id(id) {
        return Err(ApiError::NotFound);
    }
    sqlx::query_scalar("SELECT name FROM file WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.db.r)
        .await?
        .ok_or(ApiError::NotFound)
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` for a file of `size` bytes (one range only).
pub fn parse_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (size.saturating_sub(n.max(1)), size - 1)
        }
        (s, "") => (s.parse().ok()?, size - 1),
        (s, e) => (s.parse().ok()?, e.parse::<u64>().ok()?.min(size - 1)),
    };
    (start <= end && start < size).then_some((start, end))
}

async fn send_file(path: &FsPath, mime: &'static str, disposition: String, headers: &HeaderMap) -> ApiResult<Response> {
    let mut file = tokio::fs::File::open(path).await.map_err(|_| ApiError::NotFound)?;
    let size = file.metadata().await.map_err(internal)?.len();
    let range = headers.get(RANGE).and_then(|v| v.to_str().ok()).map(|h| parse_range(h, size));
    let mut resp = match range {
        Some(None) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{size}")) {
                r.headers_mut().insert(CONTENT_RANGE, v);
            }
            return Ok(r);
        }
        Some(Some((start, end))) => {
            file.seek(std::io::SeekFrom::Start(start)).await.map_err(internal)?;
            let len = end - start + 1;
            let mut r = Response::new(Body::from_stream(ReaderStream::new(file.take(len))));
            *r.status_mut() = StatusCode::PARTIAL_CONTENT;
            let h = r.headers_mut();
            h.insert(CONTENT_LENGTH, HeaderValue::from(len));
            if let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
                h.insert(CONTENT_RANGE, v);
            }
            r
        }
        None => {
            let mut r = Response::new(Body::from_stream(ReaderStream::new(file)));
            r.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from(size));
            r
        }
    };
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    // A stored file never changes; only the owner can fetch it.
    h.insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    // The preview shows PDFs in a frame of this same site.
    h.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

fn disposition(kind: &str, name: &str) -> String {
    let mut encoded = String::new();
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => encoded.push(b as char),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    format!("{kind}; filename*=UTF-8''{encoded}")
}

#[derive(serde::Deserialize)]
pub struct GetParams {
    download: Option<String>,
}

/// `GET /files/{id}/{name}` (`?download=1` always saves it).
pub async fn get_file(
    State(state): State<AppState>,
    Path((id, _name)): Path<(String, String)>,
    Query(p): Query<GetParams>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let name = stored_name(&state, &id).await?;
    let (mime, inline) = content_type(&name);
    let kind = if inline && p.download.is_none() { "inline" } else { "attachment" };
    send_file(&files_dir(&state).join(&id), mime, disposition(kind, &name), &headers).await
}

/// The LibreOffice program: `WORKTRAIL_SOFFICE`, or `soffice` / `libreoffice` on the PATH.
fn soffice() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WORKTRAIL_SOFFICE").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| ["soffice", "libreoffice"].map(|n| dir.join(n)))
        .find(|p| p.is_file())
}

fn unavailable(message: &str) -> Response {
    json_response(StatusCode::NOT_IMPLEMENTED, &json!({"error": "preview_unavailable", "message": message}))
}

/// `GET /files/{id}/preview`: the PDF of an office document, made once and kept.
pub async fn preview(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult<Response> {
    let name = stored_name(&state, &id).await?;
    if !convertible(&name) {
        return Ok(unavailable("이 형식은 미리보기로 바꿀 수 없습니다."));
    }
    let dir = files_dir(&state);
    let pdf = dir.join(format!("{id}.preview.pdf"));
    if !pdf.is_file() {
        let Some(program) = soffice() else {
            return Ok(unavailable("서버에 LibreOffice 가 없어 문서 미리보기를 만들 수 없습니다."));
        };
        // LibreOffice picks the import filter by the extension, and names its output after
        // the input: work in a folder of its own, with a plain file name.
        let work = dir.join(format!("{id}.convert"));
        let _ = tokio::fs::remove_dir_all(&work).await;
        tokio::fs::create_dir_all(&work).await.map_err(internal)?;
        let input = work.join(format!("in.{}", extension(&name)));
        tokio::fs::copy(dir.join(&id), &input).await.map_err(|_| ApiError::NotFound)?;
        let run = tokio::process::Command::new(&program)
            .arg("--headless")
            .arg("--norestore")
            .arg(format!("-env:UserInstallation=file://{}", work.join("profile").display()))
            .args(["--convert-to", "pdf", "--outdir"])
            .arg(&work)
            .arg(&input)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status();
        let done = tokio::time::timeout(std::time::Duration::from_secs(CONVERT_TIMEOUT_SECS), run).await;
        let made = work.join("in.pdf");
        let ok = matches!(done, Ok(Ok(status)) if status.success()) && made.is_file();
        if ok {
            tokio::fs::rename(&made, &pdf).await.map_err(internal)?;
        }
        let _ = tokio::fs::remove_dir_all(&work).await;
        if !ok {
            return Ok(unavailable("이 문서는 미리보기로 바꾸지 못했습니다."));
        }
    }
    send_file(&pdf, "application/pdf", disposition("inline", &format!("{name}.pdf")), &headers).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_types_and_ranges() {
        assert_eq!(clean_name("C:\\Users\\k\\발표 자료.PPTX"), "발표 자료.PPTX");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("  .. "), "file");
        assert_eq!(extension("a.tar.GZ"), "gz");
        assert_eq!(extension(".env"), "");
        assert_eq!(content_type("x.svg"), ("application/octet-stream", false));
        assert_eq!(content_type("x.html").1, false);
        assert_eq!(content_type("사진.JPG"), ("image/jpeg", true));
        assert!(convertible("보고서.hwp") && convertible("a.xlsx") && !convertible("a.pdf"));
        assert_eq!(parse_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range("bytes=90-", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-500", 100), Some((50, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 100), None);
        assert_eq!(file_url("01ABC", "발 표.pptx"), "/files/01ABC/%EB%B0%9C%20%ED%91%9C.pptx");
    }
}

// ---- the owner's own icons: a stored image under a name (typed as ":name" in a document) ----

pub const ICON_NAME_MAX_CHARS: usize = 24;

/// An icon's name: no spaces or colons (it is typed after one), not too long.
pub fn clean_icon_name(raw: &str) -> Result<String, &'static str> {
    let name = nfc_string(raw.trim());
    if name.is_empty() {
        return Err("아이콘 이름을 적어 주세요.");
    }
    if name.chars().count() > ICON_NAME_MAX_CHARS {
        return Err("아이콘 이름은 24자까지 쓸 수 있습니다.");
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, ':' | '[' | ']' | '(' | ')' | '!' | '/' | '\\')) {
        return Err("아이콘 이름에는 빈칸과 : [ ] ( ) ! / 를 쓸 수 없습니다.");
    }
    Ok(name)
}

fn is_image(name: &str) -> bool {
    content_type(name).0.starts_with("image/")
}

async fn icon_rows(state: &AppState) -> ApiResult<Vec<serde_json::Value>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT i.name, f.id, f.name FROM icon i JOIN file f ON f.id = i.file_id ORDER BY i.name")
            .fetch_all(&state.db.r)
            .await?;
    Ok(rows.into_iter().map(|(name, id, file)| json!({"name": name, "url": file_url(&id, &file)})).collect())
}

/// `GET /api/v1/icons`
pub async fn list_icons(State(state): State<AppState>) -> ApiResult<Response> {
    Ok(json_response(StatusCode::OK, &json!({"icons": icon_rows(&state).await?})))
}

#[derive(serde::Deserialize)]
pub struct IconBody {
    file_id: String,
}

/// `PUT /api/v1/icons/{name}` `{file_id}`: name a stored image (a name already used gets the new image).
pub async fn put_icon(
    State(state): State<AppState>,
    Path(name): Path<String>,
    crate::router::ApiJson(body): crate::router::ApiJson<IconBody>,
) -> ApiResult<Response> {
    let name = clean_icon_name(&name).map_err(ApiError::validation)?;
    let file = stored_name(&state, &body.file_id).await.map_err(|_| ApiError::validation("올린 파일을 찾을 수 없습니다."))?;
    if !is_image(&file) {
        return Err(ApiError::validation("아이콘은 이미지 파일(png, jpg, gif, webp)만 쓸 수 있습니다."));
    }
    sqlx::query("INSERT INTO icon (name, file_id, created_at) VALUES (?1, ?2, ?3) ON CONFLICT (name) DO UPDATE SET file_id = excluded.file_id")
        .bind(&name)
        .bind(&body.file_id)
        .bind(fmt_ts(now_ms()))
        .execute(&state.db.w)
        .await?;
    Ok(json_response(StatusCode::OK, &json!({"icon": {"name": name, "url": file_url(&body.file_id, &file)}})))
}

/// `DELETE /api/v1/icons/{name}`: the name goes; documents that already show the image keep it.
pub async fn delete_icon(State(state): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    let done = sqlx::query("DELETE FROM icon WHERE name = ?1").bind(nfc_string(name.trim())).execute(&state.db.w).await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
