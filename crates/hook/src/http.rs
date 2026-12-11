//! Blocking HTTP calls to the kjko-workspace server (flush and login only; never on the hook path).

use std::time::Duration;

/// A response we could read: status code and body text.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

fn agent(timeout: Duration) -> ureq::Agent {
    #[cfg(feature = "https")]
    {
        // ureq is built without a bundled crypto provider; install ring once per process.
        // ring (not aws-lc-rs) keeps the build to a plain C compiler on every platform; it is
        // marked deprecated in rustls only for lacking post-quantum key exchange.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(4).min(timeout)))
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent(crate::CLIENT_VERSION)
        .build()
        .into()
}

fn check_scheme(url: &str) -> Result<(), String> {
    if url.starts_with("https://") && !cfg!(feature = "https") {
        return Err(
            "이 kjko-workspace-hook은 HTTPS 지원 없이 빌드되었습니다 (cargo build --features https)".into(),
        );
    }
    Ok(())
}

fn read(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Response, String> {
    match result {
        Ok(mut resp) => {
            let status = resp.status().as_u16();
            let body = resp
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_to_string()
                .unwrap_or_default();
            Ok(Response { status, body })
        }
        Err(e) => Err(e.to_string()),
    }
}

/// POST a JSON body with a bearer token.
pub fn post_json(
    url: &str,
    token: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<Response, String> {
    check_scheme(url)?;
    read(
        agent(timeout)
            .post(url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(body),
    )
}

/// GET with a bearer token.
pub fn get(url: &str, token: &str, timeout: Duration) -> Result<Response, String> {
    check_scheme(url)?;
    read(
        agent(timeout)
            .get(url)
            .header("Authorization", format!("Bearer {token}"))
            .call(),
    )
}

/// Percent-encode one URL path segment (RFC 3986 unreserved characters stay).
pub fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(
            encode_path_segment("00893aaf-19fa_x.y~z"),
            "00893aaf-19fa_x.y~z"
        );
        assert_eq!(encode_path_segment("a/b c?d"), "a%2Fb%20c%3Fd");
        assert_eq!(encode_path_segment("세"), "%EC%84%B8");
    }

    #[test]
    fn unreachable_server_is_an_error_not_a_panic() {
        // Port 9 (discard) on loopback is closed on any sane machine.
        let r = post_json(
            "http://127.0.0.1:9/api/v1/x",
            "t",
            b"{}",
            Duration::from_secs(2),
        );
        assert!(r.is_err());
    }
}
