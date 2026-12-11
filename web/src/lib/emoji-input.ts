// ":낱말" in a plain text box (a document's title) offers the same icons as the editor does.
// A Svelte action: <input use:emojiInput />.
// The owner's own icons come first; one is put in as ":name:" and drawn as a picture where the
// title is shown.
import type { CustomIcon } from './api';
import { ownIcons, refreshIcons } from './icons.svelte';
import { findEmoji, type Emoji } from './wysiwyg/emoji';
import './wysiwyg/editor.css';

/** The ":query" that ends at the caret, with where it starts; null when there is none. */
export function emojiTrigger(text: string, caret: number): { query: string; from: number } | null {
  const m = /(?:^|\s):([^\s:]{1,20})$/.exec(text.slice(0, caret));
  return m ? { query: m[1], from: caret - m[1].length - 1 } : null;
}

type Row = { icon: CustomIcon } | { emoji: Emoji };
const textOf = (r: Row): string => ('icon' in r ? `:${r.icon.name}:` : r.emoji.ch);

export function emojiInput(input: HTMLInputElement): { destroy(): void } {
  let box: HTMLDivElement | null = null;
  let rows: Row[] = [];
  let active = 0;
  let from = 0;
  let known = 0;

  const close = (): void => {
    box?.remove();
    box = null;
    rows = [];
  };
  const pick = (r: Row): void => {
    const caret = input.selectionStart ?? input.value.length;
    const put = textOf(r);
    input.value = `${input.value.slice(0, from)}${put}${input.value.slice(caret)}`;
    const at = from + put.length;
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
        if ('icon' in e) {
          const pic = document.createElement('img');
          pic.className = 'i';
          pic.src = e.icon.url;
          pic.alt = '';
          row.append(pic);
          l.textContent = e.icon.name;
        } else {
          l.textContent = `${e.emoji.ch}  ${e.emoji.name}`;
        }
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
    if (!t) return close();
    // Asked for again when a list opens, so an icon registered a moment ago is there.
    if ([...t.query].length === 1) void refreshIcons().then((l) => l.length !== known && box && update());
    const k = t.query.normalize('NFC').toLowerCase();
    const icons = ownIcons();
    known = icons.length;
    const found: Row[] = [
      ...icons.filter((i) => i.name.toLowerCase().includes(k)).slice(0, 5).map((icon) => ({ icon })),
      ...findEmoji(t.query).map((emoji) => ({ emoji })),
    ];
    if (found.length === 0) return close();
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
