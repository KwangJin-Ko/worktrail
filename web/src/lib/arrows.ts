// "->" turns into "→" and "<-" into "←" the moment the second character is typed. Backspace right
// after puts the two characters back, as the autocorrect of other editors does.
// The editor does it with an input rule (wysiwyg/arrows.ts); plain text boxes with the action below:
// <input use:arrowInput />.

export interface Arrow {
  /** What is typed. */
  typed: string;
  /** What it becomes. */
  ch: string;
}

export const ARROWS: Arrow[] = [
  { typed: '->', ch: '→' },
  { typed: '<-', ch: '←' },
];

/** The arrow the text before the caret ends in, if any. None while a `code` span is still open
 *  (an odd number of backticks before), so `a->b` typed in one go stays code. */
export function arrowAt(before: string): Arrow | null {
  if ((before.match(/`/g)?.length ?? 0) % 2 === 1) return null;
  return ARROWS.find((a) => before.endsWith(a.typed)) ?? null;
}

type TextBox = HTMLInputElement | HTMLTextAreaElement;

export function arrowInput(input: TextBox): { destroy(): void } {
  /** The arrow just put in, while Backspace may still take it back. */
  let last: { at: number; typed: string; value: string } | null = null;
  let own = false;

  const put = (text: string, from: number, to: number): void => {
    input.setRangeText(text, from, to, 'end');
    // bind:value and the save follow the input event
    own = true;
    try {
      input.dispatchEvent(new Event('input', { bubbles: true }));
    } finally {
      own = false;
    }
  };
  const onInput = (e: Event): void => {
    if (own) return;
    last = null;
    const ie = e as InputEvent;
    if (ie.isComposing || ie.inputType !== 'insertText') return;
    const caret = input.selectionStart ?? 0;
    if (caret !== input.selectionEnd) return;
    const a = arrowAt(input.value.slice(0, caret));
    if (!a) return;
    const from = caret - a.typed.length;
    put(a.ch, from, caret);
    last = { at: from, typed: a.typed, value: input.value };
  };
  const onKey = (ev: Event): void => {
    const e = ev as KeyboardEvent;
    if (!last || e.isComposing || ['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) return;
    const l = last;
    last = null;
    if (e.key !== 'Backspace' || e.ctrlKey || e.metaKey || e.altKey) return;
    const end = l.at + 1;
    if (input.value !== l.value || input.selectionStart !== end || input.selectionEnd !== end) return;
    e.preventDefault();
    put(l.typed, l.at, end);
  };
  const forget = (): void => {
    last = null;
  };

  input.addEventListener('input', onInput);
  input.addEventListener('keydown', onKey);
  input.addEventListener('blur', forget);
  input.addEventListener('mousedown', forget);
  return {
    destroy() {
      input.removeEventListener('input', onInput);
      input.removeEventListener('keydown', onKey);
      input.removeEventListener('blur', forget);
      input.removeEventListener('mousedown', forget);
    },
  };
}
