// ":낱말" in a plain text box (a document's title) offers the same icons as the editor does.
// A Svelte action: <input use:emojiInput />.
import { findEmoji, type Emoji } from './wysiwyg/emoji';
import './wysiwyg/editor.css';

/** The ":query" that ends at the caret, with where it starts; null when there is none. */
export function emojiTrigger(text: string, caret: number): { query: string; from: number } | null {
  const m = /(?:^|\s):([^\s:]{1,20})$/.exec(text.slice(0, caret));
  return m ? { query: m[1], from: caret - m[1].length - 1 } : null;
}

export function emojiInput(input: HTMLInputElement): { destroy(): void } {
  let box: HTMLDivElement | null = null;
  let rows: Emoji[] = [];
  let active = 0;
  let from = 0;

  const close = (): void => {
    box?.remove();
    box = null;
    rows = [];
  };
  const pick = (e: Emoji): void => {
    const caret = input.selectionStart ?? input.value.length;
    input.value = `${input.value.slice(0, from)}${e.ch}${input.value.slice(caret)}`;
    const at = from + e.ch.length;
    input.setSelectionRange(at, at);
    close();
    // bind:value and the save follow the input event
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.focus();
  };
  const draw = (): void => {
    if (!box) {
      box = document.createElement('div');
      box.className = 'ws-suggest';
      box.setAttribute('role', 'listbox');
      document.body.append(box);
    }
    box.replaceChildren(
      ...rows.map((e, i) => {
        const row = document.createElement('div');
        row.className = `ws-suggest-row${i === active ? ' on' : ''}`;
        row.setAttribute('role', 'option');
        row.setAttribute('aria-selected', String(i === active));
        const l = document.createElement('span');
        l.className = 'l';
        l.textContent = `${e.ch}  ${e.name}`;
        row.append(l);
        // mousedown, so the box does not lose the focus first
        row.addEventListener('mousedown', (ev) => {
          ev.preventDefault();
          pick(e);
        });
        return row;
      }),
    );
    const r = input.getBoundingClientRect();
    box.style.left = `${Math.max(8, Math.min(r.left, window.innerWidth - 308))}px`;
    box.style.top = `${r.bottom + 4}px`;
  };
  const update = (): void => {
    const t = input.selectionStart === input.selectionEnd ? emojiTrigger(input.value, input.selectionStart ?? 0) : null;
    const found = t ? findEmoji(t.query) : [];
    if (!t || found.length === 0) return close();
    rows = found;
    from = t.from;
    active = Math.min(active, rows.length - 1);
    draw();
  };
  const onKey = (e: KeyboardEvent): void => {
    if (!box || rows.length === 0 || e.isComposing) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      active = (active + (e.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length;
      draw();
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      pick(rows[active]);
    } else if (e.key === 'Escape') {
      close();
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  };

  input.addEventListener('input', update);
  // Korean is typed through an input method: look again when a syllable is finished.
  input.addEventListener('compositionend', update);
  input.addEventListener('keyup', update);
  input.addEventListener('keydown', onKey, true);
  input.addEventListener('blur', close);
  return {
    destroy() {
      close();
      input.removeEventListener('input', update);
      input.removeEventListener('compositionend', update);
      input.removeEventListener('keyup', update);
      input.removeEventListener('keydown', onKey, true);
      input.removeEventListener('blur', close);
    },
  };
}
