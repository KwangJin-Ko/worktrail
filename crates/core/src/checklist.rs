//! Check boxes in Markdown text (`- [ ] 할 일`): finding the open ones and ticking one.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct OpenCheck {
    /// Zero-based line in the text. Together with `text` it names the box for [`set_checked`].
    pub line: usize,
    /// How many open boxes it sits under.
    pub depth: usize,
    /// The line after the box, as it is written (Markdown).
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checklist {
    pub open: Vec<OpenCheck>,
    pub done: usize,
}

/// One list line: where its marker starts, and its box if it has one.
struct ListLine<'a> {
    indent: usize,
    /// Byte position of the character between the brackets, whether it is ticked, and the text.
    check: Option<(usize, bool, &'a str)>,
}

fn list_line(line: &str) -> Option<ListLine<'_>> {
    let body = line.trim_start_matches([' ', '\t']);
    let start = line.len() - body.len();
    let indent = line[..start].chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match body.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    let after = &body[marker..];
    let rest = after.trim_start_matches([' ', '\t']);
    if rest.len() == after.len() {
        return None;
    }
    let at = start + marker + (after.len() - rest.len());
    let check = ["[ ]", "[x]", "[X]"].iter().find_map(|b| rest.strip_prefix(b).map(|t| (at + 1, *b != "[ ]", t)));
    // (a box is followed by a space, or by nothing: `[x](address)` is a link)
    let check = check.filter(|(_, _, t)| t.is_empty() || t.starts_with([' ', '\t'])).map(|(p, on, t)| (p, on, t.trim()));
    Some(ListLine { indent, check })
}

/// Calls `f` with the number and text of every line that is not inside a code fence.
fn each_line<'a>(md: &'a str, mut f: impl FnMut(usize, &'a str)) {
    let mut fence: Option<(u8, usize)> = None;
    for (no, line) in md.split('\n').enumerate() {
        let t = line.trim_start();
        let mark = t.bytes().next().filter(|b| matches!(b, b'`' | b'~'));
        let run = mark.map_or(0, |m| t.bytes().take_while(|b| *b == m).count());
        match (fence, mark) {
            (None, Some(m)) if run >= 3 => fence = Some((m, run)),
            (Some((m, n)), Some(now)) if now == m && run >= n && t[run..].trim().is_empty() => fence = None,
            (None, _) => f(no, line.trim_end_matches('\r')),
            _ => {}
        }
    }
}

pub fn checklist(md: &str) -> Checklist {
    let mut out = Checklist::default();
    // The list items a line sits in: indent, and whether that item is an open box.
    let mut above: Vec<(usize, bool)> = Vec::new();
    each_line(md, |no, line| {
        let Some(item) = list_line(line) else {
            // Text at the margin ends the list; blank and indented lines belong to the item.
            if !line.is_empty() && !line.starts_with([' ', '\t']) {
                above.clear();
            }
            return;
        };
        while above.last().is_some_and(|(i, _)| *i >= item.indent) {
            above.pop();
        }
        let mut open = false;
        match item.check {
            Some((_, true, _)) => out.done += 1,
            // An empty box is one that is still being written.
            Some((_, false, text)) if !text.is_empty() => {
                open = true;
                let depth = above.iter().filter(|(_, o)| *o).count();
                out.open.push(OpenCheck { line: no, depth, text: text.to_string() });
            }
            _ => {}
        }
        above.push((item.indent, open));
    });
    out
}

/// The text with the box at `line` (whose text is `text`) ticked or unticked. When lines were
/// added or removed above it meanwhile, the only box with that text is taken. `None`: there is
/// no such box (any more), or more than one it could be.
pub fn set_checked(md: &str, line: usize, text: &str, checked: bool) -> Option<String> {
    let mut found: Vec<(usize, usize, bool)> = Vec::new();
    let base = md.as_ptr() as usize;
    each_line(md, |no, l| {
        if let Some((at, on, t)) = list_line(l).and_then(|i| i.check)
            && t == text.trim()
        {
            // `l` is a part of `md`, so this is its place in it.
            found.push((no, l.as_ptr() as usize - base + at, on));
        }
    });
    let (_, at, on) = match found.iter().find(|(no, ..)| *no == line) {
        Some(hit) => *hit,
        None if found.len() == 1 => found[0],
        None => return None,
    };
    let mut out = md.to_string();
    if on != checked {
        out.replace_range(at..at + 1, if checked { "x" } else { " " });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(md: &str) -> Vec<(usize, usize, String)> {
        checklist(md).open.into_iter().map(|o| (o.line, o.depth, o.text)).collect()
    }

    #[test]
    fn finds_open_boxes_with_their_nesting() {
        let md = "# 제목\n- [ ] 하나\n  - [ ] 둘\n    - 보통\n      - [ ] 셋\n- [x] 끝\n  - [ ] 끝난 것 아래\n* [ ] 별\n1. [ ] 번호\n- [ ]\n- [ ] ";
        assert_eq!(
            texts(md),
            [
                (1, 0, "하나".into()),
                (2, 1, "둘".into()),
                (4, 2, "셋".into()),
                (6, 0, "끝난 것 아래".into()),
                (7, 0, "별".into()),
                (8, 0, "번호".into())
            ]
        );
        assert_eq!(checklist(md).done, 1);
    }

    #[test]
    fn code_links_and_plain_text_are_not_boxes() {
        let md = "```md\n- [ ] 예시\n```\n~~~~\n~~~\n- [ ] 예시\n~~~~\n[ ] 글\n- [x](주소) 링크\n-[ ] 붙음\n본문 - [ ] 중간\n- [ ] 진짜";
        assert_eq!(texts(md), [(11, 0, "진짜".into())]);
        assert_eq!(checklist(md).done, 0);
    }

    #[test]
    fn ticks_the_named_box_only() {
        let md = "- [ ] 같은 글\r\n- [ ] 같은 글\r\n  - [x] 아래";
        assert_eq!(set_checked(md, 1, "같은 글", true).unwrap(), "- [ ] 같은 글\r\n- [x] 같은 글\r\n  - [x] 아래");
        assert_eq!(set_checked(md, 2, "아래", false).unwrap(), "- [ ] 같은 글\r\n- [ ] 같은 글\r\n  - [ ] 아래");
        assert_eq!(set_checked(md, 2, "아래", true).unwrap(), md);
    }

    #[test]
    fn follows_a_box_that_moved_but_never_guesses() {
        assert_eq!(set_checked("새 줄\n\n- [ ] 일", 0, "일", true).unwrap(), "새 줄\n\n- [x] 일");
        assert_eq!(set_checked("- [ ] 일\n- [ ] 일", 7, "일", true), None);
        assert_eq!(set_checked("- [ ] 고친 일", 0, "일", true), None);
    }
}
