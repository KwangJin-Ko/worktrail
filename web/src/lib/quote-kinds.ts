// Kinds of a quote: a plain one, three with a meaning (notice, caution, warning) and one that
// wraps a conversation or a message brought in from elsewhere, drawn as speech bubbles. A kind
// is stored the way GitHub writes its alerts, as a first line "[!NOTE]" inside the quote, so the
// Markdown stays readable elsewhere ("[!MESSAGE]" is this program's own).
export const QUOTE_KINDS = ['note', 'caution', 'warning', 'message'] as const;
export type QuoteKind = (typeof QUOTE_KINDS)[number];

export const QUOTE_MARKER: Record<QuoteKind, string> = { note: 'NOTE', caution: 'CAUTION', warning: 'WARNING', message: 'MESSAGE' };

/** A known kind, or '' (a plain quote). */
export const quoteKind = (v: unknown): QuoteKind | '' => (QUOTE_KINDS as readonly string[]).includes(String(v)) ? (v as QuoteKind) : '';

// SLACK and MAIL were written for a short while before MESSAGE took their place.
const FIRST_LINE = /^\[!(NOTE|CAUTION|WARNING|MESSAGE|SLACK|MAIL)\][ \t]*(?:\r?\n|$)/i;

/** The kind a quote's text starts with, and the text without that line; null when it names none. */
export function splitQuoteMarker(text: string): { kind: QuoteKind; rest: string } | null {
  const m = FIRST_LINE.exec(text);
  if (!m) return null;
  const name = m[1].toLowerCase();
  return { kind: name === 'slack' || name === 'mail' ? 'message' : (name as QuoteKind), rest: text.slice(m[0].length) };
}
