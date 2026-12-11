// Deciding whether pasted text is Markdown. Many programs (messengers, note apps, web pages) put an
// HTML version on the clipboard that is nothing but one <p>/<div>/<span> per line; taken as it is,
// a text written as "- item" lines arrives as plain paragraphs. Pure functions.

/** Tags that mean the HTML itself carries the structure (lists, headings, tables, code). */
const STRUCTURE = /<(ul|ol|li|h[1-6]|table|pre|blockquote)\b/i;

export function htmlHasStructure(html: string): boolean {
  return STRUCTURE.test(html);
}

const LIST = /^\s*(?:[-*+]|\d{1,9}[.)])\s+\S/;
const STRONG_SIGNS = [
  /^ {0,3}#{1,6}\s+\S/, // heading
  /^ {0,3}(?:```|~~~)/, // fenced code
  /^\s*[-*+]\s+\[[ xX]\]\s/, // task
  /^ {0,3}\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)+\|?\s*$/, // table separator row
  /^ {0,3}>\s?\S/, // quote
];

/** Block-level Markdown in a text: a heading, a fence, a table, a quote, a task, or two list lines. */
export function looksLikeMarkdown(text: string): boolean {
  let lists = 0;
  for (const line of text.split(/\r\n?|\n/)) {
    if (STRONG_SIGNS.some((re) => re.test(line))) return true;
    if (LIST.test(line) && ++lists >= 2) return true;
  }
  return false;
}

/**
 * The text to parse as Markdown for a paste, or null when the paste should go the usual way.
 * Tabs in front of list lines become four spaces (a tab-indented outline keeps its levels).
 */
export function markdownOfPaste(text: string, html: string): string | null {
  if (!text.trim() || htmlHasStructure(html) || !looksLikeMarkdown(text)) return null;
  return text
    .replace(/\r\n?/g, '\n')
    .replace(/^[ \t]+/gm, (lead) => lead.replace(/\t/g, '    '))
    .replace(/ /g, ' ');
}
