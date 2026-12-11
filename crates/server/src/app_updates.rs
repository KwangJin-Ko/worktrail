//! Hands the desktop app out and keeps it up to date: `<data dir>/app` holds the program files
//! and `latest.json`, which the app asks for. `app publish` puts a new build there and signs it
//! with a key that never leaves this PC (`<data dir>/app-signing.key`, outside the served folder).
use crate::config::Config;
use crate::error::ApiError;
use crate::router::AppState;
use axum::body::Body;
use axum::extract::{Path as UrlPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use std::path::{Path, PathBuf};
use workspace_core::app_release::{Release, is_newer, public_key, sha256_hex, sign};

/// Name the newest build is also kept under, for the first download.
pub const STABLE_NAME: &str = "kjko-workspace-app.exe";

pub fn app_dir(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("app")
}
fn key_path(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("app-signing.key")
}

/// The signing key, made on first use.
fn signing_key(cfg: &Config) -> Result<[u8; 32], String> {
    let path = key_path(cfg);
    if let Ok(text) = std::fs::read_to_string(&path) {
        return B64.decode(text.trim()).ok().and_then(|k| k.try_into().ok()).ok_or(format!("{}: 키 파일이 잘못됐어요", path.display()));
    }
    let mut key = [0u8; 32];
    rand::fill(&mut key[..]);
    std::fs::create_dir_all(&cfg.data_dir).map_err(|e| e.to_string())?;
    std::fs::write(&path, B64.encode(key)).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

/// The public key the app must be built with (`KJKO_APP_PUBKEY`).
pub fn public_key_text(cfg: &Config) -> Result<String, String> {
    Ok(public_key(&signing_key(cfg)?))
}

pub fn latest(cfg: &Config) -> Option<Release> {
    serde_json::from_slice(&std::fs::read(app_dir(cfg).join("latest.json")).ok()?).ok()
}

fn clean_version(v: &str) -> Option<String> {
    let v = v.trim().trim_start_matches('v');
    let ok = !v.is_empty() && v.split('.').all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| v.to_string())
}

/// Puts a build into the app folder as the newest release.
pub fn publish(cfg: &Config, file: &Path, version: &str, notes: Option<String>, published_at: String) -> Result<Release, String> {
    let version = clean_version(version).ok_or("버전은 0.2.0 처럼 숫자와 점으로 적어요")?;
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err(format!("{}: 윈도우 실행 파일이 아니에요", file.display()));
    }
    let sha256 = sha256_hex(&bytes);
    if let Some(old) = latest(cfg) {
        if old.version == version && old.sha256 != sha256 {
            return Err(format!("버전 {version}은 이미 다른 파일로 올라가 있어요. 버전을 올려 주세요"));
        }
        if is_newer(&old.version, &version) {
            return Err(format!("지금 올라가 있는 {}보다 낮은 버전이에요", old.version));
        }
    }
    let release = Release {
        file: format!("kjko-workspace-app-{version}.exe"),
        size: bytes.len() as u64,
        signature: sign(&signing_key(cfg)?, &version, &sha256),
        sha256,
        version,
        notes: notes.filter(|n| !n.trim().is_empty()),
        published_at: Some(published_at),
    };
    let dir = app_dir(cfg);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for name in [release.file.as_str(), STABLE_NAME] {
        std::fs::write(dir.join(name), &bytes).map_err(|e| format!("{name}: {e}"))?;
    }
    // The file is there before the list names it.
    let tmp = dir.join("latest.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&release).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("latest.json")).map_err(|e| e.to_string())?;
    Ok(release)
}

/// `GET /app/latest.json`: open like the login page, since the app asks before anyone logged in.
pub async fn get_latest(State(state): State<AppState>) -> Response {
    match tokio::fs::read(app_dir(&state.cfg).join("latest.json")).await {
        Ok(bytes) => (
            [(CONTENT_TYPE, HeaderValue::from_static("application/json")), (CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            bytes,
        )
            .into_response(),
        Err(_) => ApiError::NotFound.into_response(),
    }
}

fn program_name(name: &str) -> bool {
    name.ends_with(".exe") && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// `GET /app/{name}`: a program file of the app folder, as a download.
pub async fn get_program(State(state): State<AppState>, UrlPath(name): UrlPath<String>) -> Response {
    if !program_name(&name) {
        return ApiError::NotFound.into_response();
    }
    let Ok(bytes) = tokio::fs::read(app_dir(&state.cfg).join(&name)).await else {
        return ApiError::NotFound.into_response();
    };
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/vnd.microsoft.portable-executable"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use workspace_core::app_release::verify;

    #[test]
    fn a_published_build_is_signed_and_versions_only_go_up() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config { data_dir: dir.path().to_path_buf(), ..Config::default() };
        let exe = dir.path().join("build.exe");
        std::fs::write(&exe, b"MZ first").unwrap();
        let r = publish(&cfg, &exe, "v0.2.0", Some("첫 판".into()), "2026-12-11T00:00:00Z".into()).unwrap();
        assert_eq!((r.version.as_str(), r.file.as_str()), ("0.2.0", "kjko-workspace-app-0.2.0.exe"));
        assert_eq!(verify(&public_key_text(&cfg).unwrap(), &r, b"MZ first"), Ok(()));
        assert_eq!(latest(&cfg), Some(r));
        assert!(app_dir(&cfg).join(STABLE_NAME).exists());
        // the key is not in the folder that is served
        assert!(!app_dir(&cfg).join("app-signing.key").exists());

        std::fs::write(&exe, b"MZ second").unwrap();
        assert!(publish(&cfg, &exe, "0.2.0", None, String::new()).is_err());
        assert!(publish(&cfg, &exe, "0.1.9", None, String::new()).is_err());
        assert!(publish(&cfg, &exe, "next", None, String::new()).is_err());
        assert_eq!(publish(&cfg, &exe, "0.2.1", None, String::new()).unwrap().version, "0.2.1");
        std::fs::write(&exe, b"not a program").unwrap();
        assert!(publish(&cfg, &exe, "0.3.0", None, String::new()).is_err());
    }

    #[test]
    fn only_program_files_are_handed_out() {
        assert!(program_name("kjko-workspace-app-0.2.0.exe"));
        assert!(!program_name("latest.json"));
        assert!(!program_name("../app-signing.key"));
        assert!(!program_name("..exe"));
    }
}
