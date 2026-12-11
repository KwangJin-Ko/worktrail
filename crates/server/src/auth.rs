//! Single-account login (argon2id + cookie session), bearer API tokens (stored as SHA-256)
//! and the origin check for cookie-authenticated mutations.

use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::router::{ApiJson, AppState};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::Json;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN, REFERER, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use workspace_core::time::{fmt_ts, now_ms};

/// Name of the session cookie.
pub const COOKIE_NAME: &str = "worktrail_session";
/// The cookie's name before the project was renamed: still read, so that a login made then
/// lasts until it runs out.
const EARLIER_COOKIE_NAME: &str = "kjko_session";

fn login_cookie_value(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, COOKIE_NAME).or_else(|| cookie_value(headers, EARLIER_COOKIE_NAME))
}
/// Lifetime of a browser session.
pub const SESSION_DAYS: i64 = 90;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// How a request was authenticated. Stored in request extensions by [`require_auth`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthKind {
    Cookie,
    Token,
}

/// Row id of the API token a bearer request was made with. Stored in request extensions by
/// [`require_auth`] next to [`AuthKind::Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenId(pub i64);

pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(64);
    for b in digest.iter() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn random_hex(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    rand::fill(&mut buf[..]);
    let mut out = String::with_capacity(n_bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_password(password: &str, phc: &str) -> bool {
    match PasswordHash::new(phc) {
        Ok(parsed) => Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}

/// Create or replace the single account. All browser sessions are signed out.
pub async fn set_password(db: &Db, username: &str, password: &str) -> Result<(), String> {
    let pw = password.to_string();
    let hash = tokio::task::spawn_blocking(move || hash_password(&pw))
        .await
        .map_err(|e| e.to_string())??;
    let now = fmt_ts(now_ms());
    let mut tx = db.begin().await.map_err(|e| e.to_string())?;
    sqlx::query(
        "INSERT INTO user (id, username, password_hash, updated_at) VALUES (1, ?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET username = ?1, password_hash = ?2, updated_at = ?3",
    )
    .bind(username)
    .bind(hash)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM session")
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

pub async fn current_username(db: &Db) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT username FROM user WHERE id = 1")
        .fetch_optional(&db.r)
        .await
        .ok()
        .flatten()
}

/// Create an API token and return it. Only its SHA-256 is stored, so it cannot be shown again.
pub async fn create_token(db: &Db, name: &str) -> Result<String, sqlx::Error> {
    let token = format!("wt_{}", random_hex(24));
    sqlx::query("INSERT INTO api_token (name, token_hash, created_at) VALUES (?1, ?2, ?3)")
        .bind(name)
        .bind(sha256_hex(token.as_bytes()))
        .bind(fmt_ts(now_ms()))
        .execute(&db.w)
        .await?;
    Ok(token)
}

/// The API tokens as the owner may see them: number, name, when made, when last used.
pub async fn list_tokens(db: &Db) -> Result<Vec<(i64, String, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, created_at, last_used_at FROM api_token ORDER BY id").fetch_all(&db.w).await
}

/// Removes a token by its number; the name it had, or `None` when there is no such token.
pub async fn remove_token(db: &Db, id: i64) -> Result<Option<String>, sqlx::Error> {
    let name: Option<(String,)> = sqlx::query_as("DELETE FROM api_token WHERE id = ?1 RETURNING name").bind(id).fetch_optional(&db.w).await?;
    Ok(name.map(|(n,)| n))
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
        .filter(|t| !t.is_empty())
}

/// Host (with port) of an `Origin` or `Referer` header value.
fn host_of_url(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

/// `Some(true)` when Origin/Referer names this server, `Some(false)` when it names another
/// host, `None` when neither header is present.
pub fn origin_matches(headers: &HeaderMap) -> Option<bool> {
    let source = headers.get(ORIGIN).or_else(|| headers.get(REFERER))?.to_str().ok()?;
    let Some(origin_host) = host_of_url(source) else {
        return Some(false);
    };
    let matches = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|h| h.eq_ignore_ascii_case(origin_host))
            .unwrap_or(false)
    };
    // `X-Forwarded-Host` covers a dev proxy or reverse proxy that rewrites `Host`. A foreign
    // page cannot set that header on a cross-site request, so accepting it is safe.
    Some(matches(HOST.as_str()) || matches("x-forwarded-host"))
}

fn session_cookie(value: &str, max_age_secs: i64, secure: bool) -> HeaderValue {
    let mut c = format!("{COOKIE_NAME}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}");
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).unwrap_or_else(|_| HeaderValue::from_static(""))
}

#[derive(Deserialize)]
pub struct LoginBody {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

/// `POST /api/v1/auth/login`
pub async fn login(State(state): State<AppState>, headers: HeaderMap, ApiJson(body): ApiJson<LoginBody>) -> ApiResult<Response> {
    // Login is not made with a cookie, but a browser always sends Origin on a POST;
    // refuse a login that a foreign page tries to trigger.
    if origin_matches(&headers) == Some(false) {
        return Err(ApiError::BadOrigin);
    }
    let row: Option<(String, String)> = sqlx::query_as("SELECT username, password_hash FROM user WHERE id = 1")
        .fetch_optional(&state.db.r)
        .await?;
    let Some((username, hash)) = row else {
        eprintln!("worktrail: login refused: no account yet. Run `worktrail set-password` first.");
        return Err(ApiError::InvalidCredentials);
    };
    let password = body.password;
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, &hash))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !ok || body.username != username {
        return Err(ApiError::InvalidCredentials);
    }

    let value = random_hex(32);
    let now = now_ms();
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM session WHERE expires_at < ?1")
        .bind(fmt_ts(now))
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO session (id_hash, created_at, expires_at, last_seen_at) VALUES (?1, ?2, ?3, ?2)")
        .bind(sha256_hex(value.as_bytes()))
        .bind(fmt_ts(now))
        .bind(fmt_ts(now + SESSION_DAYS * DAY_MS))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut resp = Json(json!({"username": username})).into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        session_cookie(&value, SESSION_DAYS * 24 * 60 * 60, state.cfg.cookie_secure),
    );
    Ok(resp)
}

/// `POST /api/v1/auth/logout`
pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(value) = login_cookie_value(&headers) {
        sqlx::query("DELETE FROM session WHERE id_hash = ?1")
            .bind(sha256_hex(value.as_bytes()))
            .execute(&state.db.w)
            .await?;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, session_cookie("", 0, state.cfg.cookie_secure));
    Ok(resp)
}

/// `GET /api/v1/me`
pub async fn me(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let username = current_username(&state.db).await.unwrap_or_default();
    Ok(Json(json!({
        "username": username,
        "tz": state.cfg.tz_name,
        "day_boundary_hour": state.cfg.day_boundary_hour,
        "today": state.cfg.today(),
    })))
}

/// Look up an API token. `Some(id)` when it is valid; its last use is recorded (at most
/// every five minutes, to keep reads write-free).
pub async fn token_id(db: &Db, token: &str) -> Result<Option<i64>, sqlx::Error> {
    let now = now_ms();
    let row: Option<(i64, Option<String>)> = sqlx::query_as("SELECT id, last_used_at FROM api_token WHERE token_hash = ?1")
        .bind(sha256_hex(token.as_bytes()))
        .fetch_optional(&db.r)
        .await?;
    let Some((id, last_used)) = row else {
        return Ok(None);
    };
    let stale = fmt_ts(now - 5 * 60 * 1000);
    if last_used.map(|l| l < stale).unwrap_or(true) {
        let db = db.clone();
        tokio::spawn(async move {
            let _ = sqlx::query("UPDATE api_token SET last_used_at = ?1 WHERE id = ?2")
                .bind(fmt_ts(now))
                .bind(id)
                .execute(&db.w)
                .await;
        });
    }
    Ok(Some(id))
}

/// Middleware for every `/api/v1/*` route except login.
pub async fn require_auth(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let headers = req.headers();
    let now = now_ms();

    if let Some(token) = bearer_token(headers) {
        return match token_id(&state.db, token).await {
            Ok(Some(id)) => {
                req.extensions_mut().insert(AuthKind::Token);
                req.extensions_mut().insert(TokenId(id));
                next.run(req).await
            }
            Ok(None) => ApiError::Unauthorized.into_response(),
            Err(e) => ApiError::from(e).into_response(),
        };
    }

    let Some(value) = login_cookie_value(headers) else {
        return ApiError::Unauthorized.into_response();
    };
    let found: Result<Option<i64>, _> = sqlx::query_scalar("SELECT 1 FROM session WHERE id_hash = ?1 AND expires_at > ?2")
        .bind(sha256_hex(value.as_bytes()))
        .bind(fmt_ts(now))
        .fetch_optional(&state.db.r)
        .await;
    match found {
        Ok(Some(_)) => {}
        Ok(None) => return ApiError::Unauthorized.into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    }
    let mutating = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if mutating && origin_matches(headers) != Some(true) {
        return ApiError::BadOrigin.into_response();
    }
    req.extensions_mut().insert(AuthKind::Cookie);
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn password_hash_round_trip() {
        let phc = hash_password("바른 비밀번호 horse").unwrap();
        assert!(phc.starts_with("$argon2id$"));
        assert!(verify_password("바른 비밀번호 horse", &phc));
        assert!(!verify_password("틀린 비밀번호", &phc));
        assert!(!verify_password("x", "not a phc string"));
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(random_hex(32).len(), 64);
        assert_ne!(random_hex(16), random_hex(16));
    }

    #[test]
    fn cookie_and_bearer_parsing() {
        let h = headers(&[
            ("cookie", "theme=dark; worktrail_session=abc123; other=1"),
            ("authorization", "Bearer wt_tok"),
        ]);
        assert_eq!(cookie_value(&h, COOKIE_NAME), Some("abc123"));
        assert_eq!(cookie_value(&h, "missing"), None);
        assert_eq!(bearer_token(&h), Some("wt_tok"));
        assert_eq!(bearer_token(&headers(&[("authorization", "Basic abc")])), None);
        assert_eq!(bearer_token(&headers(&[("authorization", "bearer   ")])), None);
    }

    #[test]
    fn origin_check() {
        let same = headers(&[("host", "home.example:8787"), ("origin", "http://home.example:8787")]);
        assert_eq!(origin_matches(&same), Some(true));
        let other = headers(&[("host", "home.example:8787"), ("origin", "https://evil.example")]);
        assert_eq!(origin_matches(&other), Some(false));
        let referer = headers(&[("host", "10.0.0.2:8787"), ("referer", "http://10.0.0.2:8787/journal/2026-12-09")]);
        assert_eq!(origin_matches(&referer), Some(true));
        let none = headers(&[("host", "10.0.0.2:8787")]);
        assert_eq!(origin_matches(&none), None);
        let null_origin = headers(&[("host", "10.0.0.2:8787"), ("origin", "null")]);
        assert_eq!(origin_matches(&null_origin), Some(false));
        let proxied = headers(&[
            ("host", "127.0.0.1:8787"),
            ("x-forwarded-host", "localhost:5173"),
            ("origin", "http://localhost:5173"),
        ]);
        assert_eq!(origin_matches(&proxied), Some(true));
    }
}
