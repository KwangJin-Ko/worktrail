// Kinds of a quote: a plain one, three with a meaning (notice, caution, warning) and two for a
// message brought in from elsewhere (a chat message, a mail). A kind is stored the way GitHub
// writes its alerts, as a first line "[!NOTE]" inside the quote, so the Markdown stays readable
// elsewhere ("[!SLACK]" and "[!MAIL]" are this program's own).
export const QUOTE_KINDS = ['note', 'caution', 'warning', 'slack', 'mail'] as const;
export type QuoteKind = (typeof QUOTE_KINDS)[number];

export const QUOTE_MARKER: Record<QuoteKind, string> = { note: 'NOTE', caution: 'CAUTION', warning: 'WARNING', slack: 'SLACK', mail: 'MAIL' };

/** A known kind, or '' (a plain quote). */
export const quoteKind = (v: unknown): QuoteKind | '' => (QUOTE_KINDS as readonly string[]).includes(String(v)) ? (v as QuoteKind) : '';

const FIRST_LINE = /^\[!(NOTE|CAUTION|WARNING|SLACK|MAIL)\][ \t]*(?:\r?\n|$)/i;

/** The kind a quote's text starts with, and the text without that line; null when it names none. */
export function splitQuoteMarker(text: string): { kind: QuoteKind; rest: string } | null {
  const m = FIRST_LINE.exec(text);
  if (!m) return null;
  return { kind: m[1].toLowerCase() as QuoteKind, rest: text.slice(m[0].length) };
}
