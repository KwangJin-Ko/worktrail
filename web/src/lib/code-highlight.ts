// Colors for code: the words of a code block get classes by what they are (keyword, string,
// comment, ...). Five languages are known, chosen per block by the name after the opening fence.
import hljs from 'highlight.js/lib/core';
import python from 'highlight.js/lib/languages/python';
import cpp from 'highlight.js/lib/languages/cpp';
import xml from 'highlight.js/lib/languages/xml';
import css from 'highlight.js/lib/languages/css';
import javascript from 'highlight.js/lib/languages/javascript';

hljs.registerLanguage('python', python);
hljs.registerLanguage('cpp', cpp);
hljs.registerLanguage('html', xml);
hljs.registerLanguage('css', css);
hljs.registerLanguage('javascript', javascript);

/** The languages a code block can be shown as: the name written after the fence, and its label. */
export const CODE_LANGS: readonly { id: string; label: string }[] = [
  { id: 'python', label: 'Python' },
  { id: 'cpp', label: 'C++' },
  { id: 'html', label: 'HTML' },
  { id: 'css', label: 'CSS' },
  { id: 'javascript', label: 'JavaScript' },
];

const ALIAS: Record<string, string> = {
  py: 'python', python3: 'python',
  'c++': 'cpp', cc: 'cpp', cxx: 'cpp', hpp: 'cpp', h: 'cpp', c: 'cpp',
  htm: 'html', xml: 'html', svg: 'html',
  js: 'javascript', jsx: 'javascript', mjs: 'javascript', ts: 'javascript', typescript: 'javascript',
};

/** The known language a fence name stands for, or '' when the block is shown without colors. */
export function codeLang(name: unknown): string {
  const n = String(name ?? '').trim().toLowerCase().split(/[\s,{]/)[0];
  const id = ALIAS[n] ?? n;
  return CODE_LANGS.some((l) => l.id === id) ? id : '';
}

/** The code as HTML with a span for each colored word; null when the language is not known. */
export function highlightHtml(code: string, lang: unknown): string | null {
  const id = codeLang(lang);
  if (!id) return null;
  try {
    return hljs.highlight(code, { language: id, ignoreIllegals: true }).value;
  } catch {
    return null;
  }
}

export interface CodeRange {
  from: number;
  to: number;
  cls: string;
}

const ENTITY: Record<string, string> = { '&amp;': '&', '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#x27;': "'" };

/** Where the colored words are, as offsets into the code (for an editor that cannot take HTML). */
export function highlightRanges(code: string, lang: unknown): CodeRange[] {
  const html = highlightHtml(code, lang);
  if (html === null) return [];
  const out: CodeRange[] = [];
  const open: { cls: string; from: number }[] = [];
  let at = 0;
  const part = /<span class="([^"]*)">|<\/span>|&(?:amp|lt|gt|quot|#x27);|[^<&]+|[<&]/g;
  for (const m of html.matchAll(part)) {
    const t = m[0];
    if (m[1] !== undefined) open.push({ cls: m[1], from: at });
    else if (t === '</span>') {
      const o = open.pop();
      if (o && at > o.from) out.push({ from: o.from, to: at, cls: o.cls });
    } else at += (ENTITY[t] ?? t).length;
  }
  // The tool's output must spell the code again; if it does not, colors would sit on wrong words.
  return at === code.length ? out : [];
}
