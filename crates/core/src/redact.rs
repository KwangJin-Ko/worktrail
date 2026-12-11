//! Best-effort secret redaction (design section 7.5).
//!
//! The hook client redacts before writing to disk and the server redacts again on ingest.
//! Regex redaction is a safety net, not a guarantee.
//!
//! Performance: every rule has a cheap substring pre-check and its regex is compiled lazily,
//! so text without anything suspicious costs a handful of `memchr` scans and no regex
//! compilation at all. This matters for the hook binary, which is started once per event.

use regex::{Captures, Regex};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::LazyLock;

/// Replacement marker.
pub const MARK: &str = "[REDACTED]";
/// Replacement for a whole command that touches a `.env` style file.
pub const ENV_COMMAND_MARK: &str = "[REDACTED: .env 파일을 다루는 명령]";

macro_rules! lazy_re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).expect("built-in redaction pattern"));
    };
}

lazy_re!(
    RE_PEM,
    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)"
);
lazy_re!(RE_URL_USERINFO, r"\b([a-zA-Z][a-zA-Z0-9+.-]*://)([^\s/@:]+)(:[^\s/@]*)?@");
lazy_re!(
    RE_AUTH_HEADER,
    r#"(?i)((?:proxy-)?authorization["']?\s*[:=]\s*["']?)((?:bearer|basic|token|digest)\s+)?[^\s"',;]+"#
);
lazy_re!(RE_BEARER, r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{12,}");
lazy_re!(RE_JWT, r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}");
// No `\b` in front of these prefixes: `secret_sk-...` or `backup_ghp_...` in a file name must
// be caught too. A letter or digit directly before means it is part of another word (`task-`).
lazy_re!(RE_SK, r"(^|[^A-Za-z0-9])sk-[A-Za-z0-9_-]{16,}");
lazy_re!(
    RE_GITHUB,
    r"(^|[^A-Za-z0-9])(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})"
);
lazy_re!(RE_AWS, r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA)[0-9A-Z]{16}\b");
lazy_re!(
    RE_SLACK,
    r"\bxox[abeoprs]-[A-Za-z0-9-]{10,}|(hooks\.slack\.com/services/)[A-Za-z0-9/]+"
);
lazy_re!(
    RE_MISC_TOKENS,
    r"\bAIza[0-9A-Za-z_-]{35}|\b[sr]k_(?:live|test)_[A-Za-z0-9]{16,}|\bnpm_[A-Za-z0-9]{36}|\bglpat-[A-Za-z0-9_-]{20,}"
);
// Token prefixes of other services (Hugging Face, Groq, xAI, PyPI, Shopify, DigitalOcean, SendGrid).
lazy_re!(
    RE_MORE_TOKENS,
    r"(^|[^A-Za-z0-9])(?:hf_[A-Za-z0-9]{16,}|gsk_[A-Za-z0-9]{20,}|xai-[A-Za-z0-9]{20,}|pypi-[A-Za-z0-9_-]{20,}|shp(?:at|ss|ca|pa)_[A-Fa-f0-9]{20,}|dop_v1_[a-f0-9]{20,}|SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,})"
);

/// One command-line argument: quoted, or up to the next whitespace. An unquoted argument
/// that starts with `-` is the next flag, not a value.
macro_rules! arg {
    () => {
        r#"("[^"]*"|'[^']*'|[^\s"'-][^\s"']*)"#
    };
}

// Any long (or single-dash) flag whose name says it carries a secret: `--token`,
// `--db-password`, `--client-secret`, `--api-key`, `-passwd`.
lazy_re!(
    RE_CLI_FLAG,
    concat!(
        r"(?i)((?:^|\s)--?[a-z0-9_-]*?(?:password|passwd|pwd|passphrase|token|secret|api[-_]?key|access[-_]?key|private[-_]?key|credential)[a-z0-9_-]*(?:=|\s+))",
        arg!()
    )
);
// Tool-specific short flags that take a password or `user:password`.
lazy_re!(
    RE_CURL_USER,
    concat!(r"(\b(?:curl|wget)\b[^|;\n]*?\s(?:-u|--user|--proxy-user)(?:\s+|=))", arg!())
);
lazy_re!(RE_CURL_COOKIE, concat!(r"(\bcurl\b[^|;\n]*?\s(?:-b|--cookie)(?:\s+|=))", arg!()));
lazy_re!(
    RE_HTTPIE_AUTH,
    concat!(r"(\bhttps?(?:\s[^|;\n]*?)?\s(?:-a|--auth)(?:\s+|=))", arg!())
);
lazy_re!(
    RE_MYSQL_P,
    concat!(
        r"(\b(?:mysql|mysqldump|mysqladmin|mysqlimport|mysqlshow|mariadb|mariadb-dump|mariadb-admin|mycli)\b[^|;\n]*?\s-p)",
        arg!()
    )
);
lazy_re!(RE_SSHPASS, concat!(r"(\bsshpass\s+(?:-[A-Za-z]+\s+)*?-p\s*)", arg!()));
lazy_re!(
    RE_LOGIN_P,
    concat!(
        r"(\b(?:docker|podman|nerdctl|helm|oras|skopeo|buildah)\b[^|;\n]*?\blogin\b[^|;\n]*?\s-p(?:\s+|=))",
        arg!()
    )
);
lazy_re!(RE_REDIS_AUTH, concat!(r"(\bredis-cli\b[^|;\n]*?\s(?:-a|--pass)(?:\s+|=))", arg!()));
lazy_re!(RE_OPENSSL_PASS, r#"((?:^|\s)-pass(?:in|out|word)?\s+["']?pass:)[^\s"']+"#);
lazy_re!(RE_OPENSSL_K, concat!(r"(\bopenssl\b[^|;\n]*?\s-k\s+)", arg!()));
// `aws configure set aws_secret_access_key VALUE`, `npm config set //host/:_authToken VALUE`,
// `git config github.token VALUE`: a secret-named setting followed by its value.
lazy_re!(
    RE_CONFIG_SET,
    concat!(
        r"(?i)(\b(?:config(?:ure)?\s+(?:--?[a-z-]+\s+)*set|git\s+config(?:\s+--?[a-z-]+)*)\s+[^\s=]*(?:password|passwd|passphrase|secret|token|api[-_]?key|access[-_]?key|private[-_]?key|credential)[^\s=]*\s+)",
        arg!()
    )
);
// `Cookie: name=value; other=value` and `Set-Cookie: ...` headers.
lazy_re!(RE_COOKIE_HEADER, r#"(?i)(\b(?:set-)?cookie["']?\s*:\s*["']?)[^\s"';=]+=[^"'\n]*"#);
// Secret-named parameters of a URL query string.
lazy_re!(
    RE_URL_QUERY,
    r#"(?i)([?&](?:key|api[-_]?key|apikey|token|access_token|id_token|refresh_token|auth|authkey|signature|sig|secret|client_secret|password|passwd|pwd|session|sessionid|sid|code)=)[^&\s"'#]+"#
);
lazy_re!(
    RE_KEY_VALUE,
    r#"(?i)\b([A-Za-z0-9_.-]*(?:password|passwd|pwd|passphrase|secret|token|api[_-]?key|apikey|access[_-]?key|private[_-]?key|credentials?)[A-Za-z0-9_.-]*)(["']?\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s"']+)"#
);
// Korean key names: `비밀번호: 값`, `토큰=값`.
lazy_re!(
    RE_KEY_VALUE_KO,
    r#"((?:비밀번호|비번|패스워드|암호|토큰|시크릿|인증\s?키|API\s?키)\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s"']+)"#
);
lazy_re!(RE_HOME_UNIX, r#"(^|[\s"'=:(\[,])(?:/home/|/Users/)[^/\s"']+"#);
lazy_re!(RE_HOME_WIN, r#"(?i)\b[a-z]:\\Users\\[^\\\s"']+"#);
// Files that exist to hold secrets: `.env*`, `.envrc`, `.netrc`, `.npmrc`, `.pgpass`,
// `.pypirc`, `.git-credentials`, cloud credential files.
lazy_re!(
    RE_ENV_FILE,
    r#"(?:^|[\s/"'=<>(~])(?:\.env(?:rc)?(?:\.[A-Za-z0-9_-]+)*|\.netrc|\.npmrc|\.pgpass|\.pypirc|\.git-credentials|\.aws/credentials|\.docker/config\.json|credentials\.json)(?:$|[\s"';|&)<>])"#
);

fn replace_if(s: &mut Cow<'_, str>, hit: bool, re: &LazyLock<Regex>, rep: &str) {
    if !hit {
        return;
    }
    let new = match re.replace_all(s, rep) {
        Cow::Owned(o) => Some(o),
        Cow::Borrowed(_) => None,
    };
    if let Some(o) = new {
        *s = Cow::Owned(o);
    }
}

fn replace_with<F>(s: &mut Cow<'_, str>, hit: bool, re: &LazyLock<Regex>, f: F)
where
    F: FnMut(&Captures<'_>) -> String,
{
    if !hit {
        return;
    }
    let new = match re.replace_all(s, f) {
        Cow::Owned(o) => Some(o),
        Cow::Borrowed(_) => None,
    };
    if let Some(o) = new {
        *s = Cow::Owned(o);
    }
}

/// `$NAME`, `${NAME}`, `$(command)`: a reference to a value, not the value itself.
fn is_shell_reference(v: &str) -> bool {
    let v = v.trim_matches('"');
    let Some(rest) = v.strip_prefix('$') else {
        return false;
    };
    if rest.starts_with('(') || rest.starts_with('{') {
        return true;
    }
    !rest.is_empty() && !rest.starts_with(|c: char| c.is_ascii_digit()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Values that are obviously not secrets; keeps `max_tokens=4096`, `token: null`,
/// `--token $TOKEN` or `--token <토큰>` readable.
fn harmless_value(v: &str) -> bool {
    let bare = v.trim_matches(|c| c == '"' || c == '\'');
    bare.is_empty()
        || bare == MARK
        || matches!(bare.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "none" | "undefined")
        || (bare.len() <= 6 && bare.bytes().all(|b| b.is_ascii_digit()))
        || (bare.starts_with('<') && bare.ends_with('>'))
        || bare.bytes().all(|b| matches!(b, b'*' | b'.' | b'-'))
        || is_shell_reference(v)
}

/// Flags that name where a secret lives or how it is used, not the secret itself:
/// `--token-file`, `--password-stdin`, `--secret-name`, `--api-key-header`.
fn flag_names_no_secret(flag_part: &str) -> bool {
    const SUFFIXES: [&str; 24] = [
        "stdin", "file", "path", "dir", "name", "id", "url", "uri", "endpoint", "type", "ttl", "length", "len", "count", "limit", "expiry",
        "expires", "header", "prefix", "env", "var", "prompt", "version", "format",
    ];
    let name = flag_part.trim().trim_end_matches('=').trim_start_matches('-').to_ascii_lowercase();
    let last = name.rsplit(['-', '_']).next().unwrap_or("");
    SUFFIXES.contains(&last)
}

/// `token.rs: ...`, `password.test.ts:12`: a source file name in compiler or grep output,
/// not a key.
fn is_source_file_name(key: &str) -> bool {
    const EXTENSIONS: [&str; 22] = [
        "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "kt", "rb", "php", "c", "h", "cpp", "cs", "md", "html", "css", "svelte",
        "vue", "sh",
    ];
    key.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// In `secret=abc&next=1` the value ends at `&next=`. A `&` that does not start another
/// `name=` pair (as in the password `Tr0ub4dor&9x`) is part of the value.
fn split_query_tail(value: &str) -> (&str, &str) {
    let bytes = value.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'&' {
            continue;
        }
        let name_len = bytes[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'[' | b']' | b'%'))
            .count();
        if name_len > 0 && bytes.get(i + 1 + name_len) == Some(&b'=') {
            return value.split_at(i);
        }
    }
    (value, "")
}

/// Redact `key=value` / `key: value` pairs whose key names a secret.
fn redact_key_values(s: &str) -> Cow<'_, str> {
    RE_KEY_VALUE.replace_all(s, |c: &Captures<'_>| {
        let (key, sep, value) = (&c[1], &c[2], &c[3]);
        if is_source_file_name(key) {
            return c[0].to_string();
        }
        if value.starts_with('"') || value.starts_with('\'') {
            return if harmless_value(value) {
                c[0].to_string()
            } else {
                format!("{key}{sep}{MARK}")
            };
        }
        // Unquoted: the value runs to the next whitespace. Cut it at a following query
        // parameter, and keep one closing punctuation mark of the surrounding text.
        let (mut secret, tail) = split_query_tail(value);
        let mut punct = "";
        if tail.is_empty()
            && !harmless_value(secret)
            && let Some(last) = secret.chars().last()
            && matches!(last, ',' | ';' | ')' | ']' | '}')
        {
            let cut = secret.len() - last.len_utf8();
            punct = &secret[cut..];
            secret = &secret[..cut];
        }
        let shown = if harmless_value(secret) { secret } else { MARK };
        // The tail was consumed by this match, so its own pairs are redacted here.
        format!("{key}{sep}{shown}{punct}{}", redact_key_values(tail))
    })
}

/// A value after a Korean key name is redacted only when it looks like a secret (ASCII, six
/// or more characters, letters mixed with digits or symbols): `비밀번호: 8자 이상` stays.
fn looks_like_secret(value: &str) -> bool {
    let v = value.trim_matches(|c| c == '"' || c == '\'');
    let v = v.trim_end_matches([',', '.', ';', ')']);
    v.len() >= 6
        && v.bytes().all(|b| b.is_ascii_graphic())
        && v.bytes().any(|b| b.is_ascii_alphabetic())
        && v.bytes().any(|b| !b.is_ascii_alphabetic())
        && !harmless_value(v)
}

/// Redact secrets in free text. Idempotent: redacting twice gives the same result.
pub fn redact(input: &str) -> String {
    redact_cow(input).into_owned()
}

fn redact_cow(input: &str) -> Cow<'_, str> {
    let mut s = Cow::Borrowed(input);
    if input.len() < 6 {
        return s;
    }
    // One lowercase copy for the case-insensitive pre-checks.
    let lower = input.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    // Redact the value of a tool-specific flag (capture 1 = everything before the value).
    let flag_value = |c: &Captures<'_>| {
        if harmless_value(&c[2]) {
            c[0].to_string()
        } else {
            format!("{}{MARK}", &c[1])
        }
    };

    replace_if(&mut s, input.contains("-----BEGIN"), &RE_PEM, MARK);
    replace_with(&mut s, input.contains("://") && input.contains('@'), &RE_URL_USERINFO, |c| {
        // `git@host` style user names without a password are not secrets.
        if c.get(3).is_none() && matches!(&c[2], "git" | "hg" | "svn") {
            c[0].to_string()
        } else {
            format!("{}{MARK}@", &c[1])
        }
    });
    replace_if(&mut s, has("authorization"), &RE_AUTH_HEADER, "${1}${2}[REDACTED]");
    replace_if(&mut s, has("bearer"), &RE_BEARER, "${1}[REDACTED]");
    replace_if(&mut s, input.contains("eyJ"), &RE_JWT, MARK);
    replace_if(&mut s, input.contains("sk-"), &RE_SK, "${1}[REDACTED]");
    replace_if(
        &mut s,
        input.contains("github_pat_") || (input.contains("gh") && input.contains('_')),
        &RE_GITHUB,
        "${1}[REDACTED]",
    );
    replace_if(
        &mut s,
        ["AKIA", "ASIA", "AGPA", "AIDA", "AROA"].iter().any(|p| input.contains(p)),
        &RE_AWS,
        MARK,
    );
    replace_if(&mut s, input.contains("xox") || has("hooks.slack.com"), &RE_SLACK, "${1}[REDACTED]");
    replace_if(
        &mut s,
        input.contains("AIza")
            || input.contains("k_live_")
            || input.contains("k_test_")
            || input.contains("npm_")
            || input.contains("glpat-"),
        &RE_MISC_TOKENS,
        MARK,
    );
    replace_if(
        &mut s,
        ["hf_", "gsk_", "xai-", "pypi-", "shp", "dop_v1_", "SG."]
            .iter()
            .any(|p| input.contains(p)),
        &RE_MORE_TOKENS,
        "${1}[REDACTED]",
    );

    // Command-line forms. Every rule is behind a cheap check for its tool name and flag.
    let dash = input.contains(" -");
    if dash {
        replace_with(
            &mut s,
            (has("curl") || has("wget")) && (input.contains(" -u") || has("user")),
            &RE_CURL_USER,
            flag_value,
        );
        replace_with(
            &mut s,
            has("curl") && (input.contains(" -b") || has("--cookie")),
            &RE_CURL_COOKIE,
            |c| {
                // `-b cookies.txt` names a file; `-b name=value` carries the cookie itself.
                if c[2].contains('=') {
                    format!("{}{MARK}", &c[1])
                } else {
                    c[0].to_string()
                }
            },
        );
        replace_with(
            &mut s,
            has("http") && (input.contains(" -a") || has("--auth")),
            &RE_HTTPIE_AUTH,
            flag_value,
        );
        replace_with(
            &mut s,
            input.contains(" -p") && (has("mysql") || has("mariadb") || has("mycli")),
            &RE_MYSQL_P,
            flag_value,
        );
        replace_with(&mut s, has("sshpass"), &RE_SSHPASS, flag_value);
        replace_with(&mut s, input.contains(" -p") && has("login"), &RE_LOGIN_P, flag_value);
        replace_with(&mut s, has("redis-cli"), &RE_REDIS_AUTH, flag_value);
        replace_if(&mut s, has("pass:"), &RE_OPENSSL_PASS, "${1}[REDACTED]");
        replace_with(&mut s, has("openssl") && input.contains(" -k"), &RE_OPENSSL_K, flag_value);
    }
    let keyish = ["password", "passwd", "pwd", "passphrase", "secret", "token", "key", "credential"]
        .iter()
        .any(|p| has(p));
    replace_with(&mut s, keyish && input.contains('-'), &RE_CLI_FLAG, |c| {
        if harmless_value(&c[2]) || flag_names_no_secret(&c[1]) {
            c[0].to_string()
        } else {
            format!("{}{MARK}", &c[1])
        }
    });
    replace_with(&mut s, keyish && has("config"), &RE_CONFIG_SET, flag_value);
    replace_if(&mut s, has("cookie") && input.contains('='), &RE_COOKIE_HEADER, "${1}[REDACTED]");
    replace_if(
        &mut s,
        input.contains('=') && (input.contains('?') || input.contains('&')),
        &RE_URL_QUERY,
        "${1}[REDACTED]",
    );
    if keyish
        && (input.contains('=') || input.contains(':'))
        && let Cow::Owned(o) = redact_key_values(&s)
    {
        s = Cow::Owned(o);
    }
    replace_with(
        &mut s,
        ["비밀번호", "비번", "패스워드", "암호", "토큰", "시크릿", "인증", "키"]
            .iter()
            .any(|p| input.contains(p))
            && (input.contains(':') || input.contains('=')),
        &RE_KEY_VALUE_KO,
        |c| {
            if looks_like_secret(&c[2]) {
                format!("{}{MARK}", &c[1])
            } else {
                c[0].to_string()
            }
        },
    );
    replace_if(
        &mut s,
        input.contains("/home/") || input.contains("/Users/"),
        &RE_HOME_UNIX,
        "${1}~",
    );
    replace_if(&mut s, has(":\\users\\"), &RE_HOME_WIN, "~");
    s
}

/// True when a shell command reads or writes a file that exists to hold secrets
/// (`.env*`, `.envrc`, `.netrc`, `.npmrc`, `.pgpass`, `.pypirc`, credential files).
pub fn touches_env_file(command: &str) -> bool {
    [".env", ".netrc", ".npmrc", ".pgpass", ".pypirc", "credentials"]
        .iter()
        .any(|p| command.contains(p))
        && RE_ENV_FILE.is_match(command)
}

/// Redact a shell command. Commands that touch `.env` style files are replaced entirely.
pub fn redact_command(command: &str) -> String {
    if command == ENV_COMMAND_MARK || touches_env_file(command) {
        return ENV_COMMAND_MARK.to_string();
    }
    redact(command)
}

/// Redact every string inside a JSON value in place. Strings under a `command` or `cmd`
/// key are treated as shell commands.
pub fn redact_value(value: &mut Value) {
    redact_value_inner(value, false);
}

fn redact_value_inner(value: &mut Value, is_command: bool) {
    match value {
        Value::String(s) => {
            let new = if is_command {
                Some(redact_command(s))
            } else {
                match redact_cow(s) {
                    Cow::Owned(o) => Some(o),
                    Cow::Borrowed(_) => None,
                }
            };
            if let Some(n) = new {
                *s = n;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| redact_value_inner(v, is_command)),
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                redact_value_inner(v, k == "command" || k == "cmd");
            }
        }
        _ => {}
    }
}

/// Redactor with extra user-supplied patterns (from the hook client's config file).
#[derive(Default)]
pub struct Redactor {
    extra: Vec<Regex>,
}

impl Redactor {
    /// Compile extra patterns. Invalid patterns are skipped and returned as error strings.
    pub fn new<S: AsRef<str>>(extra_patterns: &[S]) -> (Redactor, Vec<String>) {
        let mut extra = Vec::new();
        let mut errors = Vec::new();
        for p in extra_patterns {
            match Regex::new(p.as_ref()) {
                Ok(re) => extra.push(re),
                Err(e) => errors.push(format!("{}: {e}", p.as_ref())),
            }
        }
        (Redactor { extra }, errors)
    }

    fn apply_extra(&self, mut s: String) -> String {
        for re in &self.extra {
            if let Cow::Owned(o) = re.replace_all(&s, MARK) {
                s = o;
            }
        }
        s
    }

    pub fn redact(&self, input: &str) -> String {
        self.apply_extra(redact(input))
    }

    pub fn redact_command(&self, command: &str) -> String {
        let out = redact_command(command);
        if out == ENV_COMMAND_MARK { out } else { self.apply_extra(out) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_gone(input: &str, secret: &str) {
        let out = redact(input);
        assert!(!out.contains(secret), "secret survived: {out}");
        assert!(out.contains(MARK), "no marker in: {out}");
        assert_eq!(redact(&out), out, "not idempotent for: {input}");
    }

    #[test]
    fn plain_text_is_untouched() {
        for s in [
            "로그인 처리 함수 handle_login 을 auth.rs 로 옮겼다",
            "cargo test -p workspace-core -- --nocapture",
            "회의록 정리하고 간트 차트 막대 색을 바꿨다",
            "git commit -m \"fix: 토큰 만료 처리\"",
            "task-12345678901234567890 은 비밀값이 아니다",
            "max_tokens=4096 token: null use_token=true",
            "git clone ssh://git@github.com/acme/shop.git",
            "https://example.com/home/page 는 그대로",
            "",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn api_keys() {
        assert_gone("키는 sk-ant-api03-AbCdEfGhIjKlMnOpQrSt 입니다", "AbCdEfGhIjKlMnOpQrSt");
        assert_gone(
            "OPENAI sk-proj-abcdefghijklmnopqrstuvwxyz012345",
            "abcdefghijklmnopqrstuvwxyz012345",
        );
        assert_gone(
            "push with ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        );
        assert_gone("github_pat_11ABCDEFG0abcdefghijkl_mnopqrstuvwxyz", "11ABCDEFG0abcdefghijkl");
        assert_gone("aws AKIAIOSFODNN7EXAMPLE 사용", "AKIAIOSFODNN7EXAMPLE");
        assert_gone("slack xoxb-123456789012-abcdefghijkl", "xoxb-123456789012-abcdefghijkl");
        assert_gone("https://hooks.slack.com/services/T000/B000/XXXXXXXX", "T000/B000/XXXXXXXX");
        assert_gone(
            "google AIzaSyA-abcdefghijklmnopqrstuvwxyz01234",
            "AIzaSyA-abcdefghijklmnopqrstuvwxyz01234",
        );
        assert_gone("stripe sk_live_abcdefghijklmnop1234", "sk_live_abcdefghijklmnop1234");
        assert_gone("glpat-abcdefghijklmnopqrst", "abcdefghijklmnopqrst");
    }

    #[test]
    fn jwt_and_pem() {
        assert_gone(
            "토큰 eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV 확인",
            "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV",
        );
        let pem = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAKC\n-----END RSA PRIVATE KEY-----\nafter";
        let out = redact(pem);
        assert_eq!(out, format!("before\n{MARK}\nafter"));
        // A truncated block (no END line) is cut to the end.
        assert_eq!(redact("x -----BEGIN PRIVATE KEY-----\nMIIabc"), format!("x {MARK}"));
    }

    #[test]
    fn authorization_headers() {
        let out = redact("curl -H 'Authorization: Bearer abc.def-123456' https://api.example.com");
        assert_eq!(out, "curl -H 'Authorization: Bearer [REDACTED]' https://api.example.com");
        assert_eq!(redact("authorization=Basic dXNlcjpwYXNz"), "authorization=Basic [REDACTED]");
        assert_eq!(
            redact("헤더에 Bearer abcdefghijklmnop 를 넣는다"),
            "헤더에 Bearer [REDACTED] 를 넣는다"
        );
        assert_eq!(redact(&out), out);
    }

    #[test]
    fn key_value_pairs() {
        assert_eq!(redact("export GITHUB_TOKEN=abc123xyz"), "export GITHUB_TOKEN=[REDACTED]");
        assert_eq!(redact("DB_PASSWORD='hunter2 with space' next"), "DB_PASSWORD=[REDACTED] next");
        assert_eq!(
            redact(r#"{"password": "hunter2", "user": "kim"}"#),
            r#"{"password": [REDACTED], "user": "kim"}"#
        );
        assert_eq!(redact("api_key: abcdef123"), "api_key: [REDACTED]");
        assert_eq!(redact("client-secret=zzz&x=1"), "client-secret=[REDACTED]&x=1");
        assert_eq!(redact("비밀번호는 password=한글비번 이다"), "비밀번호는 password=[REDACTED] 이다");
        assert_eq!(redact("mytool --token abcdef --verbose"), "mytool --token [REDACTED] --verbose");
        assert_eq!(redact("mytool --api-key=abcdef"), "mytool --api-key=[REDACTED]");
    }

    #[test]
    fn urls_with_credentials() {
        assert_eq!(
            redact("postgres://admin:s3cr3t@db.internal:5432/app"),
            "postgres://[REDACTED]@db.internal:5432/app"
        );
        assert_eq!(
            redact("https://x-access-token@github.com/a/b.git"),
            "https://[REDACTED]@github.com/a/b.git"
        );
    }

    #[test]
    fn home_directories_become_tilde() {
        assert_eq!(redact("cd /home/someone/workspace/app && ls"), "cd ~/workspace/app && ls");
        assert_eq!(redact("open \"/Users/someone/Documents/a b.txt\""), "open \"~/Documents/a b.txt\"");
        assert_eq!(redact(r"type C:\Users\someone\notes.txt"), r"type ~\notes.txt");
    }

    #[test]
    fn env_commands_are_fully_redacted() {
        for cmd in [
            "cat .env",
            "cp .env.example .env.local",
            "source ./.env && run",
            "grep KEY config/.env.production",
            "echo A=1 >> .env",
        ] {
            assert_eq!(redact_command(cmd), ENV_COMMAND_MARK, "{cmd}");
        }
        assert_eq!(redact_command(ENV_COMMAND_MARK), ENV_COMMAND_MARK);
        // Not env files.
        assert_eq!(redact_command("ls src/environment.rs"), "ls src/environment.rs");
        assert_eq!(redact_command("python -m venv .venv"), "python -m venv .venv");
        assert_eq!(
            redact_command("echo $TOKEN; export API_KEY=abc123"),
            "echo $TOKEN; export API_KEY=[REDACTED]"
        );
    }

    /// Every form the security review found leaking (docs/review/2026-12-09-findings.json).
    #[test]
    fn secrets_on_a_command_line() {
        for (input, secret) in [
            ("curl -u deploy:curlpass99 https://api.example.com/v1/deploy", "curlpass99"),
            ("curl --user 'deploy:curlpass99' https://api.example.com", "curlpass99"),
            ("curl 'https://api.example.com/x?a=1&b=2' -u deploy:curlpass99", "curlpass99"),
            ("mysql -u root -pmysqlpw77 shop < dump.sql", "mysqlpw77"),
            ("mysqldump -h db -u app -p'mysqlpw77' shop", "mysqlpw77"),
            ("sshpass -p sshpw55 ssh deploy@host uptime", "sshpw55"),
            ("docker login -u me -p dockpw33 registry.example.com", "dockpw33"),
            ("redis-cli -h cache -a redispw11 ping", "redispw11"),
            ("migrate --db-password spacedpw21 up", "spacedpw21"),
            ("deploy --auth-token authtok4321abcd --env prod", "authtok4321abcd"),
            ("oauth --client-secret clisec8765 --client-id web", "clisec8765"),
            ("curl -H 'Cookie: sessid=abc987xyz654' https://example.com", "abc987xyz654"),
            ("curl -b 'sessid=abc987xyz654' https://example.com", "abc987xyz654"),
            ("Set-Cookie: kjko_session=abc987xyz654; HttpOnly", "abc987xyz654"),
            ("curl 'https://maps.example.com/api?key=qk_abcdef123456'", "qk_abcdef123456"),
            ("GET /cb?state=1&code=oauthcode998877&sig=deadbeef1234", "oauthcode998877"),
            ("openssl rsa -in key.pem -passin pass:osslpw42 -out k2.pem", "osslpw42"),
            ("openssl enc -aes-256-cbc -k osslpw42 -in a -out b", "osslpw42"),
            (
                "aws configure set aws_secret_access_key wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
                "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
            ),
            (
                "npm config set //registry.npmjs.org/:_authToken npm_tok_plain_0987",
                "npm_tok_plain_0987",
            ),
            ("git config --global github.token ghtok_plain_5544", "ghtok_plain_5544"),
            ("HF=hf_AbCdEfGhIjKlMnOpQrStUvWx python train.py", "hf_AbCdEfGhIjKlMnOpQrStUvWx"),
            ("echo 비밀번호: hangulpw1", "hangulpw1"),
            ("관리자 토큰=tok_9f8e7d6c 으로 호출", "tok_9f8e7d6c"),
            ("DB_PASSWORD=Tr0ub4dor&9xTail ./run.sh", "9xTail"),
            ("password=Tr0ub4,7yTail", "7yTail"),
            ("cp secret_sk-ant-api03-AbCdEfGhIjKlMnOpQrSt.txt /tmp/", "AbCdEfGhIjKlMnOpQrSt"),
            ("http -a deploy:httpiepw66 POST https://api.example.com", "httpiepw66"),
            ("wget --user=deploy --password=wgetpw31 https://example.com/f", "wgetpw31"),
            ("?token=aaa111bbb&password=bbb222ccc", "bbb222ccc"),
        ] {
            assert_gone(input, secret);
            // The same text as a prompt or an error line goes through `redact` as well, and a
            // command goes through `redact_command`.
            assert!(!redact_command(input).contains(secret), "command: {input}");
        }
        // The readable part of a command stays.
        assert_eq!(
            redact("curl -u deploy:curlpass99 https://api.example.com/v1/deploy"),
            "curl -u [REDACTED] https://api.example.com/v1/deploy"
        );
        assert_eq!(redact("mysql -u root -pmysqlpw77 shop"), "mysql -u root -p[REDACTED] shop");
        assert_eq!(
            redact("docker login -u me -p dockpw33 registry.example.com"),
            "docker login -u me -p [REDACTED] registry.example.com"
        );
        assert_eq!(redact("DB_PASSWORD=Tr0ub4dor&9xTail ./run.sh"), "DB_PASSWORD=[REDACTED] ./run.sh");
        assert_eq!(
            redact("https://example.com/reset?token=abc123def&next=/home"),
            "https://example.com/reset?token=[REDACTED]&next=/home"
        );
        assert_eq!(
            redact("call(password=abc123def, retries=3)"),
            "call(password=[REDACTED], retries=3)"
        );
    }

    #[test]
    fn command_lines_without_secrets_are_untouched() {
        for s in [
            "mysql -u root -p shop",
            "mysql -h db -P 3306 -u root shop",
            "docker run -p 8080:80 nginx",
            "docker login --password-stdin registry.example.com",
            "ssh -p 2222 deploy@host",
            "psql -p 5432 -U app shop",
            "curl -b cookies.txt https://example.com",
            "curl -s https://example.com/users?page=2&sort=name",
            "deploy --token $DEPLOY_TOKEN --env prod",
            "deploy --token \"${DEPLOY_TOKEN}\" --env prod",
            "kjko-workspace-hook login --server http://10.0.0.5:8787 --token <토큰>",
            "vault read --secret-name db-prod --token-file /run/token",
            "llm --max-tokens 4096 --api-key-header X-Key",
            "git config user.name kim",
            "git commit -a -m \"http 재시도 추가\"",
            "cargo test -p workspace-core token",
            "error: src/token.rs: unused import",
            "src/auth/password.test.ts:12 expected true",
            "비밀번호: 8자 이상이어야 합니다",
            "토큰: 만료되면 다시 발급",
            "쿠키 설정: HttpOnly; SameSite=Lax",
            "openssl x509 -in cert.pem -noout -text",
            "sort --key=2 data.tsv",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn secret_holding_files_make_the_whole_command_disappear() {
        for cmd in [
            "echo 'export FOO=bar123' >> .envrc",
            "cat ~/.netrc",
            "cat .npmrc",
            "echo host:5432:db:user:pw > ~/.pgpass",
            "vim ~/.aws/credentials",
            "cat ~/.git-credentials",
            "gcloud auth activate-service-account --key-file credentials.json",
        ] {
            assert_eq!(redact_command(cmd), ENV_COMMAND_MARK, "{cmd}");
        }
        for cmd in ["ls src/credentials/", "cat docs/envrc-notes.md", "npm run build"] {
            assert_eq!(redact_command(cmd), cmd);
        }
    }

    #[test]
    fn json_values_are_redacted_recursively() {
        let mut v = json!({
            "command": "cat .env",
            "description": "키 sk-ant-api03-AbCdEfGhIjKlMnOpQrSt 확인",
            "nested": [{"text": "password=abc123"}, 3, null],
            "path": "/home/someone/app/src/main.rs"
        });
        redact_value(&mut v);
        assert_eq!(v["command"], ENV_COMMAND_MARK);
        assert_eq!(v["description"], "키 [REDACTED] 확인");
        assert_eq!(v["nested"][0]["text"], "password=[REDACTED]");
        assert_eq!(v["nested"][1], 3);
        assert_eq!(v["path"], "~/app/src/main.rs");
    }

    #[test]
    fn extra_patterns() {
        let (r, errors) = Redactor::new(&["ACME-[0-9]{6}", "(unclosed"]);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            r.redact("사번 ACME-123456 과 sk-ant-api03-AbCdEfGhIjKlMnOpQrSt"),
            "사번 [REDACTED] 과 [REDACTED]"
        );
        assert_eq!(r.redact_command("cat .env"), ENV_COMMAND_MARK);
    }
}
