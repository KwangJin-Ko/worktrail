//! A release of the desktop app as the server hands it out: which version, which file, and a
//! signature the app checks before it replaces itself. The key that signs stays on the server's
//! PC; the app is built with the matching public key.
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// `latest.json` of the app folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// File name inside the app folder.
    pub file: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    /// Base64 of the Ed25519 signature over [`signed_text`].
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
}

/// `1.2.10` > `1.2.9`; anything that is not a number counts as 0, missing parts as 0.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim().trim_start_matches('v').split('.').map(|p| p.trim().parse().unwrap_or(0)).collect()
    };
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// What is signed: the version belongs to it, so an old file cannot be passed off as a new one.
fn signed_text(version: &str, sha256: &str) -> String {
    format!("kjko-workspace-app\n{version}\n{sha256}")
}

pub fn public_key(secret: &[u8; 32]) -> String {
    B64.encode(SigningKey::from_bytes(secret).verifying_key().to_bytes())
}

pub fn sign(secret: &[u8; 32], version: &str, sha256: &str) -> String {
    B64.encode(SigningKey::from_bytes(secret).sign(signed_text(version, sha256).as_bytes()).to_bytes())
}

/// The downloaded bytes are the file the release names, and the release was signed by the
/// holder of the key the app was built with.
pub fn verify(public_key: &str, release: &Release, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != release.size {
        return Err(format!("크기가 달라요 ({} / {})", bytes.len(), release.size));
    }
    let sum = sha256_hex(bytes);
    if !sum.eq_ignore_ascii_case(release.sha256.trim()) {
        return Err("파일 내용이 달라요 (sha256)".into());
    }
    let key: [u8; 32] = B64.decode(public_key.trim()).ok().and_then(|k| k.try_into().ok()).ok_or("공개 키가 잘못됐어요")?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| "공개 키가 잘못됐어요")?;
    let sig: [u8; 64] = B64.decode(release.signature.trim()).ok().and_then(|s| s.try_into().ok()).ok_or("서명이 잘못됐어요")?;
    key.verify_strict(signed_text(&release.version, &sum).as_bytes(), &Signature::from_bytes(&sig))
        .map_err(|_| "서명이 맞지 않아요".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn only_the_signed_file_of_that_version_passes() {
        let secret = [7u8; 32];
        let bytes = b"program".to_vec();
        let sha256 = sha256_hex(&bytes);
        let mut r = Release {
            version: "0.2.0".into(),
            file: "app.exe".into(),
            size: bytes.len() as u64,
            signature: sign(&secret, "0.2.0", &sha256),
            sha256,
            notes: None,
            published_at: None,
        };
        let key = public_key(&secret);
        assert_eq!(verify(&key, &r, &bytes), Ok(()));
        assert!(verify(&key, &r, b"progrbm").is_err());
        assert!(verify(&public_key(&[8u8; 32]), &r, &bytes).is_err());
        r.version = "0.3.0".into();
        assert!(verify(&key, &r, &bytes).is_err());
    }
}
