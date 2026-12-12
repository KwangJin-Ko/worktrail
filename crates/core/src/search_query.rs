//! Search query parser (contract "Query rules") and snippet builder.
//!
//! The index is an FTS5 `trigram` table, which finds substrings of 3+ characters. Shorter
//! terms (most two-syllable Korean words such as `회의`) cannot be answered by the index
//! and become `LIKE '%term%'` filters instead.
//!
//! Plan for a query string:
//! 1. NFC-normalise, pull out inline filters (`tag:`, `project:`, `kind:`, `source:`).
//! 2. `phrase`: the whole remaining text as one quoted FTS5 phrase (if it has 3+ chars).
//!    The server tries this first.
//! 3. If the phrase finds nothing: split on whitespace; terms of 3+ characters are ANDed
//!    in one MATCH expression, terms of 1-2 characters become LIKE filters.

use crate::text::nfc_string;

/// Inline filters found in the query text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InlineFilters {
    pub tag: Option<String>,
    pub project: Option<String>,
    pub kind: Option<String>,
    pub source: Option<String>,
}

/// Parsed search query.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SearchPlan {
    /// NFC-normalised free text with inline filters removed and whitespace collapsed.
    pub text: String,
    /// Whitespace-separated terms with 3+ characters.
    pub long_terms: Vec<String>,
    /// Whitespace-separated terms with 1-2 characters.
    pub short_terms: Vec<String>,
    pub filters: InlineFilters,
}

impl SearchPlan {
    /// True when there is no free text (list by recency, filters only).
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// FTS5 MATCH expression for the whole text as one phrase, if it is long enough for
    /// the trigram index.
    pub fn phrase_match(&self) -> Option<String> {
        (self.text.chars().count() >= 3).then(|| fts_quote(&self.text))
    }

    /// FTS5 MATCH expression that ANDs all long terms. `None` when every term is short.
    pub fn terms_match(&self) -> Option<String> {
        if self.long_terms.is_empty() {
            return None;
        }
        Some(self.long_terms.iter().map(|t| fts_quote(t)).collect::<Vec<_>>().join(" AND "))
    }

    /// True when splitting into terms would give a different search than the phrase.
    pub fn has_multiple_terms(&self) -> bool {
        self.long_terms.len() + self.short_terms.len() > 1
    }

    /// LIKE patterns (`%term%`, escaped for `ESCAPE '\'`) for the short terms.
    pub fn short_like_patterns(&self) -> Vec<String> {
        self.short_terms.iter().map(|t| like_pattern(t)).collect()
    }

    /// Every term, for highlighting.
    pub fn all_terms(&self) -> Vec<&str> {
        self.long_terms.iter().chain(self.short_terms.iter()).map(String::as_str).collect()
    }
}

/// Parse a raw query string.
pub fn parse_query(raw: &str) -> SearchPlan {
    parse_query_with(raw, true)
}

/// Parse a raw query string; with `inline_filters` false, `tag:x` and the like are words to
/// search for (a caller that has its own arguments for the filters).
pub fn parse_query_with(raw: &str, inline_filters: bool) -> SearchPlan {
    let normalized = nfc_string(raw);
    let mut plan = SearchPlan::default();
    let mut words: Vec<&str> = Vec::new();
    for word in normalized.split_whitespace() {
        if inline_filters
            && let Some((key, value)) = word.split_once(':')
            && !value.is_empty()
        {
            let slot = match key {
                "tag" => Some(&mut plan.filters.tag),
                "project" => Some(&mut plan.filters.project),
                "kind" => Some(&mut plan.filters.kind),
                "source" => Some(&mut plan.filters.source),
                _ => None,
            };
            if let Some(slot) = slot {
                *slot = Some(value.trim_start_matches('#').to_string());
                continue;
            }
        }
        words.push(word);
    }
    for w in &words {
        // Control characters are never searchable and U+0001/U+0002 are our snippet markers.
        let w: String = w.chars().filter(|c| !c.is_control()).collect();
        if w.is_empty() {
            continue;
        }
        if w.chars().count() >= 3 {
            if !plan.long_terms.contains(&w) {
                plan.long_terms.push(w);
            }
        } else if !plan.short_terms.contains(&w) {
            plan.short_terms.push(w);
        }
    }
    plan.text = words.join(" ").chars().filter(|c| !c.is_control()).collect();
    plan
}

/// Quote a term as an FTS5 string: wrap in double quotes and double embedded quotes.
/// Without this, input such as `auth.rs` or `a"b` is a syntax error in MATCH.
pub fn fts_quote(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 2);
    out.push('"');
    for c in term.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Build a `%term%` LIKE pattern, escaping `%`, `_` and `\` for use with `ESCAPE '\'`.
pub fn like_pattern(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 2);
    out.push('%');
    for c in term.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Snippet highlight markers (contract: U+0001 start, U+0002 end).
pub const MARK_START: char = '\u{1}';
pub const MARK_END: char = '\u{2}';

/// Lowercase copy with identical byte offsets: a character is only lowered when its
/// lowercase form has the same UTF-8 length.
fn fold_case_same_len(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(l), None) if l.len_utf8() == c.len_utf8() => out.push(l),
            _ => out.push(c),
        }
    }
    out
}

/// Find non-overlapping, case-insensitive matches of any needle. Returns sorted byte ranges.
fn find_matches(haystack_folded: &str, needles_folded: &[String]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for n in needles_folded {
        if n.is_empty() {
            continue;
        }
        for (start, m) in haystack_folded.match_indices(n.as_str()) {
            ranges.push((start, start + m.len()));
        }
    }
    ranges.sort_unstable();
    // Merge overlapping or touching ranges.
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => merged.push(r),
        }
    }
    merged
}

/// Build a plain-text snippet of about `max_chars` characters around the first match of any
/// needle, with matches wrapped in U+0001 / U+0002. Returns `None` when nothing matches.
/// Line breaks and control characters in the source are flattened to spaces.
pub fn make_snippet(text: &str, needles: &[&str], max_chars: usize) -> Option<String> {
    let folded = fold_case_same_len(text);
    let needles_folded: Vec<String> = needles.iter().map(|n| fold_case_same_len(n)).collect();
    let matches = find_matches(&folded, &needles_folded);
    let first = *matches.first()?;

    // Window: start a little before the first match, on a character boundary.
    let lead = max_chars / 4;
    let mut start = first.0;
    for (taken, (idx, _)) in text[..first.0].char_indices().rev().enumerate() {
        if taken >= lead {
            break;
        }
        start = idx;
    }
    let mut end = text.len();
    if let Some((idx, _)) = text[start..].char_indices().nth(max_chars) {
        end = start + idx;
    }
    // Never cut a match in half at the end of the window.
    if let Some(m) = matches.iter().find(|m| m.0 < end && m.1 > end) {
        end = m.1;
    }

    let mut out = String::with_capacity(end - start + 16);
    if start > 0 {
        out.push('…');
    }
    let mut pos = start;
    let push_plain = |out: &mut String, s: &str| {
        for c in s.chars() {
            out.push(if c.is_control() { ' ' } else { c });
        }
    };
    for &(ms, me) in matches.iter().filter(|m| m.0 >= start && m.1 <= end) {
        push_plain(&mut out, &text[pos..ms]);
        out.push(MARK_START);
        push_plain(&mut out, &text[ms..me]);
        out.push(MARK_END);
        pos = me;
    }
    push_plain(&mut out, &text[pos..end]);
    if end < text.len() {
        out.push('…');
    }
    Some(out)
}

/// Plain beginning of a text for results where no needle is visible in the body.
pub fn leading_snippet(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut last_space = true;
    for c in text.chars() {
        let c = if c.is_control() || c.is_whitespace() { ' ' } else { c };
        if c == ' ' && last_space {
            continue;
        }
        last_space = c == ' ';
        out.push(c);
        count += 1;
        if count >= max_chars {
            out.push('…');
            break;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_plus_char_korean_goes_to_fts() {
        let p = parse_query("회의록");
        assert_eq!(p.text, "회의록");
        assert_eq!(p.long_terms, vec!["회의록"]);
        assert!(p.short_terms.is_empty());
        assert_eq!(p.phrase_match().as_deref(), Some("\"회의록\""));
        assert_eq!(p.terms_match().as_deref(), Some("\"회의록\""));
        assert!(!p.has_multiple_terms());
    }

    #[test]
    fn two_syllable_korean_becomes_like() {
        let p = parse_query("회의");
        assert_eq!(p.phrase_match(), None);
        assert_eq!(p.terms_match(), None);
        assert_eq!(p.short_terms, vec!["회의"]);
        assert_eq!(p.short_like_patterns(), vec!["%회의%"]);
    }

    #[test]
    fn spaced_short_phrase_is_tried_as_one_phrase_first() {
        // "간트 차트" is 5 characters as a phrase, although both words are short.
        let p = parse_query("  간트   차트 ");
        assert_eq!(p.text, "간트 차트");
        assert_eq!(p.phrase_match().as_deref(), Some("\"간트 차트\""));
        assert_eq!(p.terms_match(), None);
        assert_eq!(p.short_terms, vec!["간트", "차트"]);
        assert!(p.has_multiple_terms());
    }

    #[test]
    fn mixed_korean_english_and_identifiers() {
        let p = parse_query("로그인 handle_login auth.rs 버그");
        assert_eq!(p.long_terms, vec!["로그인", "handle_login", "auth.rs"]);
        assert_eq!(p.short_terms, vec!["버그"]);
        assert_eq!(p.terms_match().as_deref(), Some("\"로그인\" AND \"handle_login\" AND \"auth.rs\""));
        assert_eq!(p.phrase_match().as_deref(), Some("\"로그인 handle_login auth.rs 버그\""));
    }

    #[test]
    fn double_quotes_are_doubled() {
        let p = parse_query("say \"hello\"");
        assert_eq!(p.phrase_match().as_deref(), Some("\"say \"\"hello\"\"\""));
        assert_eq!(p.terms_match().as_deref(), Some("\"say\" AND \"\"\"hello\"\"\""));
        assert_eq!(fts_quote("\""), "\"\"\"\"");
    }

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("5%"), "%5\\%%");
        assert_eq!(like_pattern("a_"), "%a\\_%");
        assert_eq!(like_pattern("\\"), "%\\\\%");
    }

    #[test]
    fn nfc_normalises_the_query() {
        // Decomposed "회의" (jamo) must match the precomposed form stored in the database.
        let nfd = "\u{1112}\u{116c}\u{110b}\u{1174}";
        assert_eq!(parse_query(nfd).short_terms, vec!["회의"]);
    }

    #[test]
    fn inline_filters_are_extracted() {
        let p = parse_query("tag:#회의 project:workspace kind:entry source:claude_code 배포");
        assert_eq!(p.filters.tag.as_deref(), Some("회의"));
        assert_eq!(p.filters.project.as_deref(), Some("workspace"));
        assert_eq!(p.filters.kind.as_deref(), Some("entry"));
        assert_eq!(p.filters.source.as_deref(), Some("claude_code"));
        assert_eq!(p.text, "배포");
        // Unknown prefixes and empty values stay ordinary text.
        let plain = parse_query_with("tag:#회의 배포", false);
        assert_eq!(plain.filters, InlineFilters::default());
        assert_eq!(plain.text, "tag:#회의 배포");
        let q = parse_query("http://x tag: std::fmt");
        assert_eq!(q.filters, InlineFilters::default());
        assert_eq!(q.long_terms, vec!["http://x", "tag:", "std::fmt"]);
    }

    #[test]
    fn empty_and_control_characters() {
        assert!(parse_query("").is_empty());
        assert!(parse_query("   ").is_empty());
        let p = parse_query("a\u{1}b\u{2}c");
        assert_eq!(p.long_terms, vec!["abc"]);
        assert_eq!(p.text, "abc");
    }

    #[test]
    fn duplicate_terms_are_merged() {
        let p = parse_query("테스트 테스트 버그 버그");
        assert_eq!(p.long_terms, vec!["테스트"]);
        assert_eq!(p.short_terms, vec!["버그"]);
    }

    #[test]
    fn snippet_highlights_korean_and_is_case_insensitive() {
        let text = "오늘 주간 회의에서 Handle_Login 리팩터링을 논의했다.\n다음 회의는 금요일.";
        let s = make_snippet(text, &["회의", "handle_login"], 200).unwrap();
        assert_eq!(
            s,
            "오늘 주간 \u{1}회의\u{2}에서 \u{1}Handle_Login\u{2} 리팩터링을 논의했다. 다음 \u{1}회의\u{2}는 금요일."
        );
        assert!(make_snippet(text, &["없는말"], 200).is_none());
        assert!(make_snippet(text, &[""], 200).is_none());
    }

    #[test]
    fn snippet_windows_long_text_on_char_boundaries() {
        let text = format!("{}찾는단어{}", "가".repeat(300), "나".repeat(300));
        let s = make_snippet(&text, &["찾는단어"], 40).unwrap();
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains("\u{1}찾는단어\u{2}"));
        // 40 window chars (10 of them before the match) + 2 markers + 2 ellipses
        assert_eq!(s.chars().count(), 40 + 2 + 2);
        assert!(s.starts_with(&format!("…{}\u{1}", "가".repeat(10))));
    }

    #[test]
    fn snippet_merges_overlapping_matches() {
        let s = make_snippet("abcabcabc", &["abca", "cab"], 50).unwrap();
        assert_eq!(s, "\u{1}abcabcab\u{2}c");
    }

    #[test]
    fn leading_snippet_flattens_whitespace() {
        assert_eq!(leading_snippet("## 요약\n\n로그인   수정\n", 100), "## 요약 로그인 수정");
        assert_eq!(leading_snippet("가나다라마", 3), "가나다…");
    }
}
