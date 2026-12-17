// What a collapsed journal card says under its title, read from the Markdown body.
// Auto-written bodies use the fixed sections 요약 / 한 일 / 최종 선택과 이유 / 테스트 / 남은 일.
import { splitImageAlt } from './image-size';

export interface EntryOutline {
  /** One line that adds something to the title ('' when the body has nothing more to say). */
  line: string;
  /** Open items under "남은 일". */
  remaining: number;
}

interface Section {
  name: string;
  items: { text: string; done: boolean }[];
}

/** Sections whose first line is preferred for the one-line summary, in this order. */
const PREFERRED = ['', '요약', '최종 선택과 이유', '한 일'];
const TODO = '남은 일';

/** Inline Markdown marks removed, for a line of plain text. */
export function plainInline(text: string): string {
  return text
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, (_, alt: string) => splitImageAlt(alt).alt)
    .replace(/\[\[([^\][|]+)\|([^\][]+)\]\]/g, '$2')
    .replace(/\[\[([^\][]+)\]\]/g, '$1')
    .replace(/(?<![\w\])])\[([^\][]+)\]\([^)\s]*(?:\s+"[^"]*")?\)/g, '$1')
    .replace(/(\*\*|__)(?=\S)(.+?)(?<=\S)\1/g, '$2')
    .replace(/~~(?=\S)(.+?)(?<=\S)~~/g, '$1')
    .replace(/`+([^`]+)`+/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

function sections(body: string): Section[] {
  const out: Section[] = [{ name: '', items: [] }];
  let fence: string | null = null;
  for (const raw of body.split(/\r?\n/)) {
    const line = raw.trim();
    const f = /^(`{3,}|~{3,})/.exec(line);
    if (f) {
      if (fence === null) fence = f[1][0];
      else if (f[1][0] === fence) fence = null;
      continue;
    }
    if (fence !== null || !line) continue;
    const h = /^#{1,6}\s+(.*?)\s*#*$/.exec(line);
    if (h) {
      out.push({ name: plainInline(h[1]), items: [] });
      continue;
    }
    if (/^([-*_])(\s*\1){2,}$/.test(line) || /^\|?\s*:?-{1,}:?\s*(\|\s*:?-{1,}:?\s*)*\|?$/.test(line)) continue; // rule, table delimiter
    const m = /^(?:>\s*)*(?:[-*+]\s+|\d+[.)]\s+)?(?:\[([ xX])\]\s+)?(.*)$/.exec(line)!;
    const text = plainInline(m[2].replace(/^\|/, '').replace(/\|$/, '').replace(/\s*\|\s*/g, ' · '));
    if (text) out[out.length - 1].items.push({ text, done: m[1] !== undefined && m[1] !== ' ' });
  }
  return out;
}

const key = (s: string) => s.normalize('NFC').replace(/[\s.!?。·]+/g, '').toLowerCase();

export function entryOutline(body: string, title: string): EntryOutline {
  const all = sections(body ?? '');
  const t = key(title ?? '');
  const fresh = (text: string) => key(text) !== t;
  let line = '';
  const order = [
    ...PREFERRED.map((name) => all.filter((s) => s.name === name)).flat(),
    ...all.filter((s) => !PREFERRED.includes(s.name) && s.name !== TODO),
  ];
  for (const s of order) {
    const hit = s.items.find((i) => fresh(i.text));
    if (hit) {
      line = hit.text;
      break;
    }
  }
  const remaining = all.filter((s) => s.name === TODO).reduce((n, s) => n + s.items.filter((i) => !i.done).length, 0);
  return { line, remaining };
}

/**
 * The body as shown on an open card: a leading "## 요약" section that only repeats the title is
 * left out (the title is printed right above). Display only - the stored body is not touched.
 */
export function bodyForDisplay(body: string, title: string): string {
  const m = /^\s*##\s+요약\s*\n+([^\n]+)\n*(?=\n##\s|\s*$)/.exec(body ?? '');
  if (!m || !title.trim()) return body;
  if (key(plainInline(m[1])) !== key(title)) return body;
  return body.slice(m[0].length).replace(/^\n+/, '');
}
