// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { createWysiwyg, type WysiwygHandle } from './editor';
import { filterSlash } from './suggest';
import { headingsOf, headingKey, wikiHref, wikiParts } from '../heading-links';

let handle: WysiwygHandle | undefined;
afterEach(async () => {
  await handle?.destroy();
  handle = undefined;
  document.body.innerHTML = '';
});

async function open(value: string, titles: Record<string, string[]> = {}): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  handle = await createWysiwyg(root, {
    value,
    onChange: () => {},
    linkSource: { titles: async () => Object.keys(titles), headings: async (t) => titles[t] ?? [] },
  });
  handle.view.focus();
  return handle;
}
function type(h: WysiwygHandle, text: string): void {
  const { view } = h;
  for (const ch of text) {
    const { from, to } = view.state.selection;
    const handled = view.someProp('handleTextInput', (f) => f(view, from, to, ch, () => view.state.tr.insertText(ch, from, to)));
    if (!handled) view.dispatch(view.state.tr.insertText(ch, from, to));
  }
}
function key(h: WysiwygHandle, k: string): void {
  const e = new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true });
  h.view.someProp('handleKeyDown', (f) => f(h.view, e));
}
const rows = () => [...document.querySelectorAll('.ws-suggest-row .l')].map((r) => r.textContent);
const tick = () => new Promise((r) => setTimeout(r, 0));

describe('helpers', () => {
  it('splits a target and builds the address', () => {
    expect(wikiParts('문서 A#둘째 제목')).toEqual({ title: '문서 A', heading: '둘째 제목' });
    expect(wikiParts('문서 A')).toEqual({ title: '문서 A', heading: '' });
    expect(wikiHref('문서 A#둘째')).toBe(`/pages?title=${encodeURIComponent('문서 A')}&h=${encodeURIComponent('둘째')}`);
    expect(wikiHref('#둘째')).toBe(`#${encodeURIComponent('둘째')}`);
  });
  it('reads heading lines, not the ones inside code', () => {
    const md = '# 하나\n\n```\n# 코드 안\n```\n\n## **둘** `셋` ##\n본문 # 아님\n### [링크](x) 넷\n';
    expect(headingsOf(md)).toEqual([{ level: 1, text: '하나' }, { level: 2, text: '둘 셋' }, { level: 3, text: '링크 넷' }]);
    expect(headingKey('  둘  셋! ')).toBe(headingKey('둘 셋'));
  });
  it('filters the formats by label or keyword', () => {
    expect(filterSlash('').length).toBeGreaterThan(8);
    expect(filterSlash('표').map((i) => i.id)).toEqual(['table']);
    expect(filterSlash('h2').map((i) => i.id)).toEqual(['h2']);
    expect(filterSlash('목록').map((i) => i.id)).toEqual(['bullet', 'ordered']);
    expect(filterSlash('링크').map((i) => i.id)).toEqual(['link']);
  });
});

describe('the "/" list', () => {
  it('opens on a slash, narrows while typing and applies the format', async () => {
    const h = await open('');
    type(h, '/');
    expect(rows()).toContain('제목 1');
    type(h, '제목');
    expect(rows()).toEqual(['제목 1', '제목 2', '제목 3']);
    key(h, 'ArrowDown');
    key(h, 'Enter');
    expect(document.querySelector('.ws-suggest')).toBeNull();
    type(h, '둘째');
    expect(h.getMarkdown().trim()).toBe('## 둘째');
  });
  it('makes a task, a table and a code block', async () => {
    let h = await open('');
    type(h, '/할일');
    key(h, 'Enter');
    type(h, '장보기');
    expect(h.getMarkdown().trim()).toBe('- [ ] 장보기');
    await h.destroy();
    h = await open('');
    type(h, '/표');
    key(h, 'Enter');
    expect(h.view.dom.querySelector('table')).not.toBeNull();
    await h.destroy();
    h = await open('');
    type(h, '/코드');
    key(h, 'Enter');
    expect(h.view.dom.querySelector('pre')).not.toBeNull();
  });
  it('Escape closes it and leaves the text; a slash inside a word does nothing', async () => {
    const h = await open('');
    type(h, '/');
    key(h, 'Escape');
    expect(document.querySelector('.ws-suggest')).toBeNull();
    type(h, 'a/b');
    expect(document.querySelector('.ws-suggest')).toBeNull();
    expect(h.getMarkdown().trim()).toBe('/a/b');
  });
});

describe('the "[[" list', () => {
  it('offers documents, then the headings of one, and writes the link', async () => {
    const h = await open('', { '설계 메모': ['한 줄 요약', '로그인 처리'], 회의록: [] });
    type(h, '[[');
    await tick();
    expect(rows()).toEqual(['설계 메모', '회의록']);
    type(h, '설계');
    await tick();
    key(h, 'Tab');
    await tick();
    await tick();
    expect(rows()).toEqual(['한 줄 요약', '로그인 처리']);
    key(h, 'ArrowDown');
    key(h, 'Enter');
    expect(h.getMarkdown().trim()).toBe('[[설계 메모#로그인 처리]]');
    const a = h.view.dom.querySelector<HTMLAnchorElement>('a.wikilink')!;
    expect(a.textContent).toBe('설계 메모 › 로그인 처리');
    expect(a.getAttribute('href')).toContain('&h=');
  });
  it('links a heading of the document itself', async () => {
    const h = await open('# 처음\n\n## 다음 단계\n\n');
    const { view } = h;
    const end = view.state.doc.content.size;
    view.dispatch(view.state.tr.insert(end, view.state.schema.nodes.paragraph.create()));
    const { TextSelection } = await import('@milkdown/kit/prose/state');
    view.dispatch(view.state.tr.setSelection(TextSelection.atEnd(view.state.doc)));
    type(h, '[[#다음');
    expect(rows()).toEqual(['다음 단계']);
    key(h, 'Enter');
    expect(h.getMarkdown()).toContain('[[#다음 단계]]');
  });
});

describe('the ":" list and numbered records', () => {
  it('writes an icon found by a Korean or English word', async () => {
    const h = await open('');
    type(h, ':완료');
    expect(rows()[0]).toContain('✅');
    key(h, 'Enter');
    type(h, ' 끝 :rocket');
    key(h, 'Enter');
    expect(h.getMarkdown().trim()).toBe('✅ 끝 🚀');
  });
  it('leaves a time and a plain colon alone', async () => {
    const h = await open('');
    type(h, '10:30 회의: 안건');
    expect(document.querySelector('.ws-suggest')).toBeNull();
  });
  it('links a Claude Code record by its number', async () => {
    const root = document.createElement('div');
    document.body.append(root);
    handle = await createWysiwyg(root, {
      value: '',
      onChange: () => {},
      linkSource: { titles: async () => ['회고'], headings: async () => [], records: async () => [{ code: 'CC-12', title: '검색 정렬 [수정]' }, { code: 'CC-3', title: '로그인' }] },
    });
    handle.view.focus();
    type(handle, '[[cc-12');
    await tick();
    await tick();
    expect(rows()).toEqual(['CC-12 검색 정렬  수정']);
    key(handle, 'Enter');
    expect(handle.getMarkdown().trim()).toBe('[[CC-12|CC-12 검색 정렬  수정]]');
    expect(handle.view.dom.querySelector('a.wikilink.missing')).toBeNull();
  });
});
