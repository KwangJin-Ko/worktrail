//! Small text helpers: NFC normalisation and character-safe truncation.

use std::borrow::Cow;
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

/// NFC-normalise a string. Borrowed when the input is already NFC (the common case).
pub fn nfc(s: &str) -> Cow<'_, str> {
    if s.is_ascii() || is_nfc_quick(s.chars()) == IsNormalized::Yes {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.nfc().collect())
    }
}

/// NFC-normalise into an owned string.
pub fn nfc_string(s: &str) -> String {
    nfc(s).into_owned()
}

/// Truncate to at most `max_chars` characters (not bytes). Appends `…` when something was cut.
pub fn truncate_chars(s: &str, max_chars: usize) -> Cow<'_, str> {
    if s.len() <= max_chars {
        return Cow::Borrowed(s);
    }
    match s.char_indices().nth(max_chars) {
        None => Cow::Borrowed(s),
        Some((idx, _)) => {
            let mut out = String::with_capacity(idx + 3);
            out.push_str(s[..idx].trim_end());
            out.push('…');
            Cow::Owned(out)
        }
    }
}

/// First non-empty line of a text, trimmed.
pub fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfc_composes_decomposed_hangul() {
        // "한글" written as conjoining jamo (NFD) must become precomposed syllables.
        let nfd = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
        assert_eq!(nfc(nfd), "한글");
        assert!(matches!(nfc("한글 already"), Cow::Borrowed(_)));
    }

    #[test]
    fn truncate_counts_characters_not_bytes() {
        assert_eq!(truncate_chars("가나다라마", 3), "가나다…");
        assert_eq!(truncate_chars("가나다", 3), "가나다");
        assert_eq!(truncate_chars("abc", 10), "abc");
        assert_eq!(truncate_chars("", 0), "");
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(first_line("\n\n  로그인 수정  \n둘째 줄"), "로그인 수정");
        assert_eq!(first_line(""), "");
    }
}
