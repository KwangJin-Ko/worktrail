// What Enter should do at the end of a Markdown list line (used by the CodeMirror editor).

export type ListContinuation =
  | { kind: 'insert'; text: string } // continue the list with this text after the cursor
  | { kind: 'clear' } // the item was empty: remove the marker and leave the list
  | null; // not a list line

const LIST_RE = /^(\s*)(?:([-*+])|(\d+)([.)]))(\s+)(\[[ xX]\]\s+)?/;

export function listContinuation(lineText: string): ListContinuation {
  const m = LIST_RE.exec(lineText);
  if (!m) return null;
  if (m[0].length === lineText.length) return { kind: 'clear' };
  const marker = m[2] ?? `${Number(m[3]) + 1}${m[4]}`;
  return { kind: 'insert', text: `\n${m[1]}${marker} ${m[6] ? '[ ] ' : ''}` };
}
