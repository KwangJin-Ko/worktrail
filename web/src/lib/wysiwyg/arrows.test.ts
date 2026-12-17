// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { TextSelection } from '@milkdown/kit/prose/state';
import { createWysiwyg, type WysiwygHandle } from './editor';

let handle: WysiwygHandle | undefined;
afterEach(async () => {
  await handle?.destroy();
  handle = undefined;
  document.body.innerHTML = '';
});

async function open(value: string): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  handle = await createWysiwyg(root, { value, onChange: () => {} });
  handle.view.focus();
  return handle;
}
/** Put the caret right after the first place `text` is found. */
function caretAfter(h: WysiwygHandle, text: string): void {
  const { view } = h;
  let at = -1;
  view.state.doc.descendants((node, pos) => {
    if (at < 0 && node.isText && node.text!.includes(text)) at = pos + node.text!.indexOf(text) + text.length;
  });
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at)));
}
function caretAtEnd(h: WysiwygHandle): void {
  h.view.dispatch(h.view.state.tr.setSelection(TextSelection.atEnd(h.view.state.doc)));
}
function type(h: WysiwygHandle, text: string): void {
  const { view } = h;
  for (const ch of text) {
    const { from, to } = view.state.selection;
    const handled = view.someProp('handleTextInput', (f) => f(view, from, to, ch, () => view.state.tr.insertText(ch, from, to)));
    if (!handled) view.dispatch(view.state.tr.insertText(ch, from, to));
  }
}
/** Whether the editor took the key (otherwise the browser deletes one character). */
function backspace(h: WysiwygHandle): boolean {
  const e = new KeyboardEvent('keydown', { key: 'Backspace', keyCode: 8, bubbles: true, cancelable: true });
  return !!h.view.someProp('handleKeyDown', (f) => f(h.view, e));
}

describe('arrows in the editor', () => {
  it('turns -> and <- into arrows as the second character is typed', async () => {
    const h = await open('');
    type(h, 'a ->');
    expect(h.view.state.doc.textContent).toBe('a →');
    type(h, ' b <-');
    expect(h.view.state.doc.textContent).toBe('a → b ←');
    expect(h.getMarkdown().trim()).toBe('a → b ←');
  });

  it('works right after a word too', async () => {
    const h = await open('');
    type(h, 'A->B');
    expect(h.view.state.doc.textContent).toBe('A→B');
  });

  it('Backspace right after puts the typed characters back', async () => {
    const h = await open('');
    type(h, 'x ->');
    backspace(h);
    expect(h.view.state.doc.textContent).toBe('x ->');
    type(h, ' <-');
    backspace(h);
    expect(h.view.state.doc.textContent).toBe('x -> <-');
  });

  it('after more typing Backspace is the ordinary one again', async () => {
    const h = await open('');
    type(h, '->a');
    expect(backspace(h)).toBe(false);
    expect(h.view.state.doc.textContent).toBe('→a');
  });

  it('leaves code blocks alone', async () => {
    const h = await open('```\nx\n```');
    caretAtEnd(h);
    type(h, ' -> <-');
    expect(h.view.state.doc.textContent).toBe('x -> <-');
  });

  it('leaves `code` typed in one go alone', async () => {
    const h = await open('');
    type(h, 'run `x->y` then ->');
    expect(h.getMarkdown().trim()).toBe('run `x->y` then →');
  });

  it('leaves inline code alone', async () => {
    const h = await open('see `ab` here');
    caretAfter(h, 'a');
    type(h, '->');
    expect(h.getMarkdown().trim()).toBe('see `a->b` here');
  });
});
