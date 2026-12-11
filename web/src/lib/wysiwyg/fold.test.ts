// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { createWysiwyg, type WysiwygHandle } from './editor';
import { foldKey, sections } from './fold';

const MD = '# 가\n\n가 본문\n\n## 가-1\n\n가-1 본문\n\n# 나\n\n```sh\na\nb\nc\nd\ne\n```\n';

describe('folding', () => {
  let h: WysiwygHandle | undefined;
  afterEach(async () => {
    await h?.destroy();
    h = undefined;
    document.body.innerHTML = '';
    localStorage.clear();
  });
  const make = async (key?: string) => {
    const root = document.createElement('div');
    document.body.append(root);
    h = await createWysiwyg(root, { value: MD, onChange: () => {}, foldKey: key });
    return h.view;
  };
  const press = (view: WysiwygHandle['view'], el: Element) =>
    view.someProp('handleDOMEvents', (h) => h.mousedown?.call(undefined, view, { target: el, preventDefault() {} } as unknown as MouseEvent) || undefined);

  it('a heading hides what is below it up to the next heading of its level', async () => {
    const view = await make('doc1');
    const secs = sections(view.state.doc);
    expect(secs.map((s) => s.hidden.length)).toEqual([3, 1, 1]);
    const buttons = view.dom.querySelectorAll('button.ws-fold-heading');
    expect(buttons.length).toBe(3);
    press(view, buttons[0]);
    expect(view.dom.querySelectorAll('.ws-fold-hidden').length).toBe(3);
    expect(view.dom.querySelector('h1')!.classList.contains('ws-folded')).toBe(true);
    // the text is untouched, and the fold is remembered for this document
    expect(h!.getMarkdown()).toContain('가-1 본문');
    expect(localStorage.getItem('kjko-workspace.fold.doc1')).toBe('["h:1:가"]');
    press(view, view.dom.querySelector('button.ws-fold-heading')!);
    expect(view.dom.querySelectorAll('.ws-fold-hidden').length).toBe(0);
    expect(localStorage.getItem('kjko-workspace.fold.doc1')).toBeNull();
  });

  it('a code block folds, and a remembered fold comes back', async () => {
    localStorage.setItem('kjko-workspace.fold.doc2', '["c:0","h:2:가-1"]');
    const view = await make('doc2');
    expect(view.dom.querySelector('pre')!.classList.contains('ws-code-folded')).toBe(true);
    expect(view.dom.querySelector('.ws-fold-foot.on .ws-fold-end')!.textContent).toBe('펼치기 · 전체 5줄');
    expect(view.dom.querySelectorAll('.ws-fold-hidden').length).toBe(1);
    expect(foldKey.getState(view.state)!.length).toBe(2);
    press(view, view.dom.querySelector('button.ws-fold-code')!);
    expect(view.dom.querySelector('pre')!.classList.contains('ws-code-folded')).toBe(false);
    // the switch below the block does the same as the one at its top
    expect(view.dom.querySelector('.ws-fold-end')!.textContent).toBe('접기');
    press(view, view.dom.querySelector('.ws-fold-end')!);
    expect(view.dom.querySelector('pre')!.classList.contains('ws-code-folded')).toBe(true);
    // pressing a folded block opens it
    press(view, view.dom.querySelector('pre code') ?? view.dom.querySelector('pre')!);
    expect(view.dom.querySelector('pre')!.classList.contains('ws-code-folded')).toBe(false);
  });
});
