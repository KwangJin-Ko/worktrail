// Links to a heading of a document: [[문서 제목#제목 줄]], or [[#제목 줄]] for the document itself.
// Pure functions plus one DOM helper; shared by the editor, the read-only renderer and the pages view.

/** The two halves of a wiki link target. A target without "#" is a whole document. */
export function wikiParts(target: string): { title: string; heading: string } {
  const at = target.indexOf('#');
  if (at < 0) return { title: target.trim(), heading: '' };
  return { title: target.slice(0, at).trim(), heading: target.slice(at + 1).trim() };
}

/** CC-12: the number of a Claude Code session (its journal entries carry it). */
export function isRecordCode(target: string): boolean {
  return /^CC-\d+$/i.test(target.trim());
}

/** Where a wiki link leads. `#...` alone stays in the document (the click is handled in place). */
export function wikiHref(target: string): string {
  const { title, heading } = wikiParts(target);
  if (!title) return `#${encodeURIComponent(heading)}`;
  return `/pages?title=${encodeURIComponent(title)}${heading ? `&h=${encodeURIComponent(heading)}` : ''}`;
}

/** What two spellings of a heading are compared by: letters and digits only, lower case. */
export function headingKey(text: string): string {
  return text.normalize('NFC').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
}

/** The heading lines of a Markdown text (not inside code fences), as plain text, in order. */
export function headingsOf(markdown: string): { level: number; text: string }[] {
  const out: { level: number; text: string }[] = [];
  let fence: string | null = null;
  for (const line of markdown.split(/\r\n?|\n/)) {
    const f = /^ {0,3}(`{3,}|~{3,})/.exec(line);
    if (f) {
      if (fence === null) fence = f[1][0];
      else if (f[1][0] === fence) fence = null;
      continue;
    }
    if (fence !== null) continue;
    const m = /^ {0,3}(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$/.exec(line);
    if (!m) continue;
    const text = m[2]
      .replace(/!?\[\[([^\]|]*\|)?([^\]]*)\]\]/g, '$2')
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/[*_`~]+/g, '')
      .replace(/\\(.)/g, '$1')
      .trim();
    if (text) out.push({ level: m[1].length, text });
  }
  return out;
}

/** Scroll to the heading inside `root` whose text is `heading`; false when there is none. */
export function scrollToHeading(root: ParentNode, heading: string): boolean {
  const want = headingKey(heading);
  if (!want) return false;
  const all = [...root.querySelectorAll<HTMLElement>('h1, h2, h3, h4, h5, h6')];
  const hit = all.find((h) => headingKey(h.textContent ?? '') === want) ?? all.find((h) => headingKey(h.textContent ?? '').includes(want));
  if (!hit) return false;
  hit.scrollIntoView?.({ block: 'start', behavior: 'smooth' });
  hit.classList.add('heading-flash');
  setTimeout(() => hit.classList.remove('heading-flash'), 1600);
  return true;
}
