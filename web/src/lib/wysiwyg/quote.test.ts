// @vitest-environment jsdom
// Quotes of a kind in the editor: read from and written as a first line "[!NOTE]" in the quote.
import { afterEach, describe, expect, it } from 'vitest';
import { TextSelection } from '@milkdown/kit/prose/state';
import { createWysiwyg, type WysiwygHandle } from './editor';
import { setQuoteKind, splitAlert } from './quote';
import { renderMarkdown } from '../markdown';

let handle: WysiwygHandle | null = null;
async function open(value: string): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  handle = await createWysiwyg(root, { value, onChange: () => {} });
  return handle;
}
afterEach(async () => {
  await handle?.destroy();
  handle = null;
  document.body.innerHTML = '';
});

/** Puts the caret at the end of the first textblock and types there, so the document is written anew. */
function typeInFirstBlock(h: WysiwygHandle, text: string): void {
  let end = -1;
  h.view.state.doc.descendants((node, pos) => {
    if (end < 0 && node.isTextblock) end = pos + 1 + node.content.size;
    return end < 0;
  });
  h.view.dispatch(h.view.state.tr.setSelection(TextSelection.create(h.view.state.doc, end)).insertText(text, end));
  h.flush();
}

describe('a quote of a kind', () => {
  it('is read from its first line, which is not shown as text', async () => {
    const h = await open('> [!WARNING]\n> 전원을 끄고 작업한다\n');
    const quote = h.view.state.doc.firstChild!;
    expect(quote.type.name).toBe('blockquote');
    expect(quote.attrs.kind).toBe('warning');
    expect(quote.textContent).toBe('전원을 끄고 작업한다');
    expect(h.view.dom.querySelector('blockquote')?.getAttribute('data-kind')).toBe('warning');
  });

  it('is written back with that line when the quote is edited', async () => {
    const h = await open('> [!NOTE]\n> 참고\n');
    typeInFirstBlock(h, ' 사항');
    expect(h.getMarkdown()).toBe('> [!NOTE]\n> 참고 사항\n');
  });

  it('changes kind, and a plain quote has no first line', async () => {
    const h = await open('> 본문\n');
    typeInFirstBlock(h, '!');
    expect(setQuoteKind(h.view, 'caution')).toBe(true);
    h.flush();
    expect(h.getMarkdown()).toBe('> [!CAUTION]\n> 본문!\n');
    setQuoteKind(h.view, '');
    h.flush();
    expect(h.getMarkdown()).toBe('> 본문!\n');
  });

  it('keeps a list that follows the first line', async () => {
    const h = await open('> [!NOTE]\n> - 하나\n> - 둘\n');
    expect(h.view.state.doc.firstChild!.attrs.kind).toBe('note');
    typeInFirstBlock(h, '!');
    expect(h.getMarkdown()).toBe('> [!NOTE]\n> - 하나!\n> - 둘\n');
  });

  it('leaves a quote alone whose first line only looks like one', () => {
    const quote = { type: 'blockquote', children: [{ type: 'paragraph', children: [{ type: 'text', value: '[!TIP]\n본문' }] }] };
    expect(splitAlert(quote)).toEqual({ kind: '', children: quote.children });
  });
});

describe('a quote of a kind when read', () => {
  const dom = (html: string): HTMLElement => Object.assign(document.createElement('div'), { innerHTML: html });
  it('is marked and loses its first line', () => {
    const el = dom(renderMarkdown('> [!CAUTION]\n> 조심\n\n> 그냥 인용\n\n> [!NOTE]\n>\n> - 목록'));
    const quotes = [...el.querySelectorAll('blockquote')];
    expect(quotes.map((q) => q.getAttribute('data-kind'))).toEqual(['caution', null, 'note']);
    expect(quotes[0].textContent?.trim()).toBe('조심');
    expect(quotes[2].querySelector('li')?.textContent).toBe('목록');
    expect(el.textContent).not.toContain('[!');
  });
});
