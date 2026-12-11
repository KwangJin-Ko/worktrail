//! Keeping the app up to date from the server: ask for `latest.json`, fetch the file when it is
//! newer, check it against the key this app was built with, and put it in place of the running
//! program. The new program runs from the next start.
use std::time::Duration;
use workspace_core::app_release::{Release, is_newer, verify};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Public key of the server that may update this app (`WORKTRAIL_APP_PUBKEY` at build time).
/// Without it the app never replaces itself.
pub const PUBLIC_KEY: Option<&str> = option_env!("WORKTRAIL_APP_PUBKEY");

/// A file larger than this is not an app release.
const MAX_BYTES: u64 = 300 * 1024 * 1024;

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into()
}

/// Whether the server answers at all (the window shows the address form when it does not).
pub fn reachable(server: &str) -> bool {
    match agent(Duration::from_secs(4)).get(format!("{server}/app/latest.json")).call() {
        Ok(_) => true,
        // An answer with an error status is still an answer from a server.
        Err(ureq::Error::StatusCode(_)) => true,
        Err(_) => false,
    }
}

pub fn latest(server: &str) -> Result<Option<Release>, String> {
    match agent(Duration::from_secs(15)).get(format!("{server}/app/latest.json")).call() {
        Ok(mut r) => r.body_mut().read_json::<Release>().map(Some).map_err(|e| format!("latest.json: {e}")),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(format!("latest.json: {e}")),
    }
}

/// The release to move to, if the server has one newer than this program.
pub fn wanted(server: &str) -> Result<Option<Release>, String> {
    Ok(latest(server)?.filter(|r| is_newer(&r.version, VERSION)))
}

/// A release file name is a plain name: no folders, nothing that walks out of the app folder.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

pub fn download(server: &str, release: &Release) -> Result<Vec<u8>, String> {
    let key = PUBLIC_KEY.ok_or("이 앱은 업데이트 키 없이 만들어졌어요")?;
    if !plain_name(&release.file) {
        return Err(format!("파일 이름이 이상해요: {}", release.file));
    }
    if release.size > MAX_BYTES {
        return Err(format!("파일이 너무 커요: {}", release.size));
    }
    let mut res = agent(Duration::from_secs(600))
        .get(format!("{server}/app/{}", release.file))
        .call()
        .map_err(|e| format!("{}: {e}", release.file))?;
    let bytes = res.body_mut().with_config().limit(MAX_BYTES).read_to_vec().map_err(|e| format!("{}: {e}", release.file))?;
    verify(key, release, &bytes)?;
    Ok(bytes)
}

/// Fetch, check and put in place. `Ok(Some(version))` when the next start runs a new version.
pub fn run(server: &str) -> Result<Option<String>, String> {
    let Some(release) = wanted(server)? else { return Ok(None) };
    let bytes = download(server, &release)?;
    let dir = crate::settings::local_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("update.tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("임시 파일: {e}"))?;
    let done = self_replace::self_replace(&tmp).map_err(|e| format!("바꿔 넣기: {e}"));
    let _ = std::fs::remove_file(&tmp);
    done.map(|()| Some(release.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_file_names_stay_inside_the_folder() {
        assert!(plain_name("worktrail-app-0.2.0.exe"));
        assert!(!plain_name("../x.exe"));
        assert!(!plain_name("a/b.exe"));
        assert!(!plain_name(".hidden"));
        assert!(!plain_name(""));
    }
}
