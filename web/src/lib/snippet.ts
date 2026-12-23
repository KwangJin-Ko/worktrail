// Search snippets arrive as plain text with U+0001 / U+0002 around matches (docs/api-v1.md).
// Escape first, then turn the markers into <mark>, so server text can never inject markup.

const HL_START = '\u0001';
const HL_END = '\u0002';

export function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function snippetToHtml(snippet: string): string {
  const escaped = escapeHtml(snippet);
  let out = '';
  let open = false;
  for (const ch of escaped) {
    if (ch === HL_START) {
      if (!open) {
        out += '<mark>';
        open = true;
      }
    } else if (ch === HL_END) {
      if (open) {
        out += '</mark>';
        open = false;
      }
    } else {
      out += ch;
    }
  }
  if (open) out += '</mark>';
  return out;
}

/** Plain text of a snippet with the markers removed (for titles/aria). */
export function snippetToText(snippet: string): string {
  return snippet.replaceAll(HL_START, '').replaceAll(HL_END, '');
}

// ---- display cleaning -------------------------------------------------------------------------
// The server cuts the snippet out of the Markdown source and flattens line breaks to spaces, so it
// reads '## 요약 ... ## 한 일 - `GET /x` - **...** [[...]]'. cleanSnippet() takes the Markdown
// marks out again. It works on plain text and returns plain text with the same markers; escaping
// and <mark> still happen afterwards in snippetToHtml(), so nothing here can add markup.

/** Text without the markers, plus one flag per UTF-16 unit: is it inside a match? */
interface Flagged {
  text: string;
  on: boolean[];
}
/** Literal text to put (never highlighted), or a [from, to) range of the source to keep with its flags. */
type Piece = string | readonly [number, number];

/** Section break while cleaning; becomes ' · '. A control character, so it cannot be in a snippet. */
const SEP = '\u0003';

function toFlagged(snippet: string): Flagged {
  let text = '';
  const on: boolean[] = [];
  let open = false;
  for (let i = 0; i < snippet.length; i++) {
    const ch = snippet[i];
    if (ch === HL_START) open = true;
    else if (ch === HL_END) open = false;
    else {
      text += ch === SEP ? ' ' : ch;
      on.push(open);
    }
  }
  return { text, on };
}

function fromFlagged(f: Flagged): string {
  let out = '';
  let open = false;
  for (let i = 0; i < f.text.length; i++) {
    if (f.on[i] !== open) {
      out += open ? HL_END : HL_START;
      open = !open;
    }
    out += f.text[i];
  }
  return open ? out + HL_END : out;
}

/**
 * Replace every match of `re` (flags `dg`) by the pieces `fn` returns; null leaves the match alone.
 * The markers are not in the text, so a match inside or across Markdown marks cannot hide them, and
 * what is kept keeps its highlight.
 */
function rewrite(src: Flagged, re: RegExp, fn: (m: RegExpExecArray) => Piece[] | null): Flagged {
  let text = '';
  const on: boolean[] = [];
  const keep = (a: number, b: number) => {
    text += src.text.slice(a, b);
    for (let i = a; i < b; i++) on.push(src.on[i]);
  };
  let pos = 0;
  re.lastIndex = 0;
  for (let m = re.exec(src.text); m; m = re.exec(src.text)) {
    if (m[0] === '') {
      re.lastIndex += 1;
      continue;
    }
    const pieces = fn(m);
    if (!pieces) continue;
    keep(pos, m.index);
    for (const p of pieces) {
      if (typeof p === 'string') {
        text += p;
        for (let i = 0; i < p.length; i++) on.push(false);
      } else keep(p[0], p[1]);
    }
    pos = m.index + m[0].length;
  }
  keep(pos, src.text.length);
  return { text, on };
}

/** The range of capture group `n`, or an empty piece when it did not take part. */
function group(m: RegExpExecArray, n: number): Piece {
  return m.indices?.[n] ?? '';
}

const isDigit = (ch: string | undefined) => ch !== undefined && ch >= '0' && ch <= '9';

/**
 * A snippet for display: Markdown marks removed, sections joined with ' · '. Kept on purpose:
 * single `*` and `_` (glob patterns, `__init__`), `>` and `|` (they are also ordinary characters),
 * and anything the snippet window cut in half. With `title`, a leading section that only repeats
 * the title is dropped (the row shows the title right above), unless the only match is in it.
 */
export function cleanSnippet(snippet: string, title = ''): string {
  let f = toFlagged(snippet);
  const startsWithHeading = /^#{1,6}\s/.test(f.text);

  // code: fence lines (with their language word), then the backticks of inline code
  f = rewrite(f, /`{3,}[A-Za-z0-9_+-]*\s?|~{3,}[A-Za-z0-9_+-]*\s?/dg, () => []);
  f = rewrite(f, /`+/dg, () => []);
  // images and links keep their text; wiki links keep the label, or the title
  // (not after a word character: 'handlers[name](req)' is code, not a link)
  f = rewrite(f, /(?<![\w\])])!?\[([^\][]*)\]\((?:[^()\s]|\([^()\s]*\))*\)/dg, (m) => [group(m, 1)]);
  f = rewrite(f, /\[\[([^\][|]+)(?:\|([^\][]+))?\]\]/dg, (m) => [group(m, m[2] !== undefined ? 2 : 1)]);
  // a wiki link the window cut: '…title]] rest' at the start, 'rest [[title…' at the end
  f = rewrite(f, /^([^\][]*)\]\]/dg, (m) => [group(m, 1)]);
  f = rewrite(f, /\[\[([^\][]*)$/dg, (m) => [group(m, 1)]);
  // bold and strike-through, only as a pair around text ('src/**/*.ts' stays)
  f = rewrite(f, /\*\*(?=\S)([^*]+?)(?<=\S)\*\*/dg, (m) => [group(m, 1)]);
  f = rewrite(f, /~~(?=\S)([^~]+?)(?<=\S)~~/dg, (m) => [group(m, 1)]);
  // headings and rules start a new section
  // (a mark may also sit right after the '…' of a snippet cut out of the middle; the '…' stays)
  f = rewrite(f, /(^…?|\s)#{1,6}\s+/dg, (m) => [m[1].trim(), SEP]);
  f = rewrite(f, /(^…?|\s)(?:-{3,}|\*{3,}|_{3,})(?=\s|$)/dg, (m) => [m[1].trim(), SEP]);
  // list items (and their check boxes); '3 - 5' between digits is a range, not a list
  f = rewrite(f, /(^…?|\s)[-*]\s+(?:\[[ xX]\]\s+)?/dg, (m) => {
    const before = f.text[m.index - 1];
    const after = f.text[m.index + m[0].length];
    return m.index > 0 && isDigit(before) && isDigit(after) ? null : [m[1].trim(), SEP];
  });

  // characters the editor wrote as entities ('&#x20;' keeps a space at the end of a line); a
  // window that cut one in half leaves nothing of it
  f = rewrite(f, /&(?:#x([0-9a-f]{1,6})|#(\d{1,7})|(amp|lt|gt|quot|nbsp));/dgi, (m) => {
    if (m[3]) return [{ amp: '&', lt: '<', gt: '>', quot: '"', nbsp: ' ' }[m[3].toLowerCase()] ?? ''];
    const code = m[1] ? parseInt(m[1], 16) : Number(m[2]);
    return [code < 32 || code === 127 || code > 0x10ffff ? ' ' : String.fromCodePoint(code)];
  });
  f = rewrite(f, /&#(?:x[0-9a-f]{0,6}|\d{0,7})(…?)$/dgi, (m) => [group(m, 1)]);

  // one space between words, one ' · ' between sections, none at the ends (an ellipsis stays)
  f = rewrite(f, /\s+/dg, (m) => (m[0] === ' ' ? null : [' ']));
  f = rewrite(f, /^(…?)[ \u0003]+/dg, (m) => [group(m, 1)]);
  f = rewrite(f, /(?:[ \u0003]+|(?<=[ \u0003])#{1,6})+(…?)$/dg, (m) => [group(m, 1)]);

  // The journal template opens with '## 요약' and the summary is often the title again.
  if (startsWithHeading) f = dropLead(f, /^요약(?= |\u0003|$)[ \u0003]*/);
  // A section that is exactly the title goes, unless it holds the only match (the reason the row
  // is listed). Twice, for a heading that repeats a first line that repeats the title.
  const t = title.normalize('NFC').trim();
  for (let round = 0; round < 2 && t.length >= 2 && f.text.startsWith(t); round++) {
    const tail = /^[.!?]?(?: *\u0003[ \u0003]*| *$)/.exec(f.text.slice(t.length));
    if (!tail) break;
    const cut = t.length + tail[0].length;
    if (f.on.slice(0, cut).some(Boolean) && !f.on.slice(cut).some(Boolean)) break;
    f = { text: f.text.slice(cut), on: f.on.slice(cut) };
  }

  f = rewrite(f, / *\u0003[ \u0003]*/dg, () => [' · ']);
  return fromFlagged(f);
}

/** Remove a leading label when no match is highlighted inside it. */
function dropLead(f: Flagged, re: RegExp): Flagged {
  const m = re.exec(f.text);
  if (!m || f.on.slice(0, m[0].length).some(Boolean)) return f;
  return { text: f.text.slice(m[0].length), on: f.on.slice(m[0].length) };
}
