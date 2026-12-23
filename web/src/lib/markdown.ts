// Markdown -> sanitized HTML. Loaded lazily (see markdown-lazy.ts) so the shell paints first.
import { tr } from './i18n';
import MarkdownIt from 'markdown-it';
import DOMPurify from 'dompurify';
import { wikiHref, wikiParts } from './heading-links';
import { linkDecor, shortLinkText } from './file-links';
import { splitQuoteMarker } from './quote-kinds';
import { highlightHtml } from './code-highlight';
import { parseTableSizes } from './table-sizes';
import { splitImageAlt } from './image-size';

const md = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: true,
  typographer: false,
  // Colored words for the languages lib/code-highlight.ts knows; '' leaves the block to markdown-it.
  highlight: (code, lang) => highlightHtml(code, lang) ?? '',
});

/** [[Title]] and [[Title|label]] become links to /pages?title=Title (resolved by the pages view). */
md.inline.ruler.before('link', 'wikilink', (state, silent) => {
  const src = state.src;
  const pos = state.pos;
  if (src.charCodeAt(pos) !== 0x5b || src.charCodeAt(pos + 1) !== 0x5b) return false;
  const end = src.indexOf(']]', pos + 2);
  if (end < 0) return false;
  const inner = src.slice(pos + 2, end);
  if (!inner.trim() || inner.includes('\n') || inner.includes('[[')) return false;
  if (!silent) {
    const bar = inner.indexOf('|');
    const target = (bar >= 0 ? inner.slice(0, bar) : inner).trim();
    const label = (bar >= 0 ? inner.slice(bar + 1) : inner).trim() || target;
    if (!target) return false;
    const { title, heading } = wikiParts(target);
    const open = state.push('wikilink_open', 'a', 1);
    open.attrs = [
      ['href', wikiHref(target)],
      ['class', 'wikilink'],
      ['data-wiki', title],
      ['data-heading', heading],
    ];
    const text = state.push('text', '', 0);
    text.content = label === target && heading ? (title ? `${title} › ${heading}` : heading) : label;
    state.push('wikilink_close', 'a', -1);
  }
  state.pos = end + 2;
  return true;
});

// Remote images are not loaded: a stored text (also one written automatically from a session) must
// not make the browser call an address of its choosing. They are shown as a link to open by hand.
md.renderer.rules.image = (tokens, idx, options, env, self) => {
  const token = tokens[idx];
  const src = String(token.attrGet('src') ?? '');
  const { alt, width } = splitImageAlt(self.renderInlineAsText(token.children ?? [], options, env));
  if (SAFE_SRC.test(src.trim())) {
    // The width written after the name (![사진|320](…)) is the width it is shown at.
    token.attrSet('alt', alt);
    if (width) token.attrSet('width', String(width));
    return `<img${self.renderAttrs(token)}>`;
  }
  const label = md.utils.escapeHtml(tr('이미지: {name}', { name: alt || src }));
  return `<a class="remote-img" href="${md.utils.escapeHtml(src)}" title="${md.utils.escapeHtml(tr('외부 이미지는 자동으로 불러오지 않습니다. 누르면 새 탭에서 엽니다.'))}">${label}</a>`;
};

// A quote whose first line is "[!NOTE]", "[!CAUTION]", "[!WARNING]" or "[!MESSAGE]" is a quote of that kind:
// the line is taken away and the quote is marked (drawn with its icon and color by the style sheet).
md.core.ruler.after('block', 'quote_kinds', (state) => {
  const tokens = state.tokens;
  for (let i = 0; i + 2 < tokens.length; i++) {
    if (tokens[i].type !== 'blockquote_open' || tokens[i + 1].type !== 'paragraph_open' || tokens[i + 2].type !== 'inline') continue;
    const found = splitQuoteMarker(tokens[i + 2].content);
    if (!found) continue;
    tokens[i].attrSet('data-kind', found.kind);
    if (found.rest) tokens[i + 2].content = found.rest;
    // Nothing but the marker in that paragraph: paragraph_open, inline, paragraph_close go.
    else tokens.splice(i + 1, 3);
  }
});

// A comment line after a table holds the widths of its columns and the heights of its rows
// (lib/table-sizes.ts): the table gets them and the line is not shown.
md.core.ruler.after('block', 'table_sizes', (state) => {
  const tokens = state.tokens;
  for (let i = 0; i + 3 < tokens.length; i++) {
    if (tokens[i].type !== 'table_close' || tokens[i + 1].type !== 'paragraph_open' || tokens[i + 2].type !== 'inline') continue;
    const sizes = parseTableSizes(tokens[i + 2].content);
    if (!sizes) continue;
    let row = -1;
    let col = 0;
    for (let j = i - 1; j >= 0 && tokens[j].type !== 'table_open'; j--) if (tokens[j].type === 'tr_open') row++;
    const rows = row + 1;
    row = rows;
    for (let j = i - 1; j >= 0 && tokens[j].type !== 'table_open'; j--) {
      const t = tokens[j];
      if (t.type === 'tr_open') {
        row--;
        const h = sizes.rows[row];
        if (h) t.attrSet('height', String(h));
      }
    }
    for (let j = i - 1; j >= 0 && tokens[j].type !== 'table_open'; j--) if (tokens[j].type === 'th_open') col++;
    let c = col;
    for (let j = i - 1; j >= 0 && tokens[j].type !== 'table_open'; j--) {
      if (tokens[j].type !== 'th_open') continue;
      c--;
      const w = sizes.cols[c];
      if (w) tokens[j].attrSet('width', String(w));
    }
    tokens.splice(i + 1, 3);
  }
});

// GitHub-style task items: "- [ ] 할 일" / "- [x] 한 일" get a (read-only) box instead of the brackets.
md.core.ruler.after('inline', 'task_items', (state) => {
  const tokens = state.tokens;
  for (let i = 2; i < tokens.length; i++) {
    const inline = tokens[i];
    if (inline.type !== 'inline' || tokens[i - 1].type !== 'paragraph_open' || tokens[i - 2].type !== 'list_item_open') continue;
    const first = inline.children?.[0];
    const m = first?.type === 'text' ? /^\[([ xX])\]\s+/.exec(first.content) : null;
    if (!first || !m) continue;
    const checked = m[1] !== ' ';
    first.content = first.content.slice(m[0].length);
    tokens[i - 2].attrJoin('class', checked ? 'task done' : 'task');
    const box = new state.Token('html_inline', '', 0);
    box.content = `<span class="task-box" role="img" aria-label="${checked ? tr('완료') : tr('할 일')}">${checked ? '✓' : ''}</span>`;
    inline.children!.unshift(box);
  }
});

const SAFE_HREF = /^(https?:|mailto:|\/(?!\/)|#)/i;
/** Images: same-origin paths only (no scheme-relative //host). */
const SAFE_SRC = /^\/(?!\/)/;
const EXTERNAL = /^https?:/i;

let hooked = false;
function ensureHooks(): void {
  if (hooked) return;
  hooked = true;
  DOMPurify.addHook('afterSanitizeAttributes', (node) => {
    if (!(node instanceof Element)) return;
    if (node.tagName === 'A') {
      const href = node.getAttribute('href');
      if (href !== null && !SAFE_HREF.test(href.trim())) {
        // javascript:, data:, vbscript:, file: and anything else unexpected loses its target.
        node.removeAttribute('href');
        // A path is worth reading (which file?); a scheme such as javascript: is not.
        if (!/^[a-z][a-z0-9+.-]+:/i.test(href.trim())) node.setAttribute('title', href.trim());
      } else if (href !== null && EXTERNAL.test(href.trim())) {
        node.setAttribute('target', '_blank');
        node.setAttribute('rel', 'noopener noreferrer');
      }
      if (href !== null && !node.classList.contains('wikilink') && !node.classList.contains('remote-img')) {
        // A stored file is a chip with its type; an outside address is named by its service.
        for (const [k, v] of Object.entries(linkDecor(href.trim()))) {
          if (k === 'class') node.classList.add(v);
          else node.setAttribute(k, v);
        }
        // A bare address is shown short; the whole of it stays in the tooltip.
        const shown = (node.textContent ?? '').trim();
        const short = shown === href.trim() || shown === href.trim().replace(/^https?:\/\//, '') ? shortLinkText(href.trim()) : null;
        if (short) {
          node.textContent = short;
          node.setAttribute('title', href.trim());
        }
      }
    }
    if (node.tagName === 'IMG') {
      const src = node.getAttribute('src');
      if (src !== null && !SAFE_SRC.test(src.trim())) node.removeAttribute('src');
      node.setAttribute('loading', 'lazy');
    }
  });
}

export function renderMarkdown(source: string): string {
  ensureHooks();
  const raw = md.render(source ?? '');
  return DOMPurify.sanitize(raw, {
    USE_PROFILES: { html: true },
    ADD_ATTR: ['data-wiki', 'data-heading', 'data-kind', 'data-badge', 'data-service', 'target'],
    FORBID_TAGS: ['style', 'form', 'input', 'button', 'textarea', 'select', 'iframe', 'object', 'embed'],
    FORBID_ATTR: ['style', 'srcset'],
  });
}

/** Titles referenced by [[...]] in a document (used to show which links have no page yet). */
export function wikiTargets(source: string): string[] {
  const out = new Set<string>();
  const re = /\[\[([^\[\]\n]+?)\]\]/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(source))) {
    const t = wikiParts(m[1].split('|')[0]).title;
    if (t) out.add(t);
  }
  return [...out];
}
