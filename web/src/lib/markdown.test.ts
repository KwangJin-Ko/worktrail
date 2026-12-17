// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { renderMarkdown, wikiTargets } from './markdown';

function dom(html: string): HTMLElement {
  const el = document.createElement('div');
  el.innerHTML = html;
  return el;
}

describe('renderMarkdown', () => {
  it('renders the journal headings and lists', () => {
    const el = dom(renderMarkdown('## 요약\n검색을 고쳤다.\n\n## 한 일\n- `auth.rs` 수정\n- 테스트 추가'));
    expect(el.querySelectorAll('h2')).toHaveLength(2);
    expect(el.querySelectorAll('li')).toHaveLength(2);
    expect(el.querySelector('code')?.textContent).toBe('auth.rs');
  });

  it('does not let raw HTML through', () => {
    const html = renderMarkdown('<script>alert(1)</script><img src=x onerror=alert(1)> <b>굵게</b>');
    const el = dom(html);
    expect(el.querySelector('script')).toBeNull();
    expect(el.querySelector('img')).toBeNull();
    expect(el.querySelector('b')).toBeNull();
    expect(html).not.toMatch(/<script|<img/i);
    expect(el.textContent).toContain('<b>굵게</b>');
  });

  it('neutralizes javascript: and data: links', () => {
    for (const src of [
      '[x](javascript:alert(1))',
      '[x](JaVaScRiPt:alert(1))',
      '[x](data:text/html;base64,PHNjcmlwdD4=)',
      '[x](vbscript:msgbox(1))',
      '<javascript:alert(1)>',
    ]) {
      const el = dom(renderMarkdown(src));
      for (const a of el.querySelectorAll('a')) {
        expect(a.getAttribute('href') ?? '').not.toMatch(/^\s*(javascript|data|vbscript):/i);
      }
      expect(el.innerHTML).not.toMatch(/href="\s*(javascript|data|vbscript):/i);
    }
  });

  it('opens external links in a new tab without opener', () => {
    const a = dom(renderMarkdown('[문서](https://example.com/a)')).querySelector('a')!;
    expect(a.getAttribute('href')).toBe('https://example.com/a');
    expect(a.getAttribute('target')).toBe('_blank');
    expect(a.getAttribute('rel')).toBe('noopener noreferrer');
  });

  it('keeps in-app links in the same tab', () => {
    const a = dom(renderMarkdown('[일지](/journal/2026-12-09)')).querySelector('a')!;
    expect(a.getAttribute('href')).toBe('/journal/2026-12-09');
    expect(a.getAttribute('target')).toBeNull();
  });

  it('renders [[wiki links]] with an optional label', () => {
    const el = dom(renderMarkdown('참고: [[검색 설계]] 와 [[workspace 로드맵|로드맵]]'));
    const links = [...el.querySelectorAll('a.wikilink')];
    expect(links).toHaveLength(2);
    expect(links[0].getAttribute('data-wiki')).toBe('검색 설계');
    expect(links[0].getAttribute('href')).toBe(`/pages?title=${encodeURIComponent('검색 설계')}`);
    expect(links[0].textContent).toBe('검색 설계');
    expect(links[1].getAttribute('data-wiki')).toBe('workspace 로드맵');
    expect(links[1].textContent).toBe('로드맵');
  });

  it('leaves wiki syntax alone inside code', () => {
    const el = dom(renderMarkdown('`[[아님]]`\n\n```\n[[아님]]\n```'));
    expect(el.querySelector('a.wikilink')).toBeNull();
  });

  it('does not load remote images: they become a link, same-origin images stay images', () => {
    const el = dom(renderMarkdown('![원격](https://example.invalid/x.png) ![프로토콜 없음](//example.invalid/y.png) ![로컬](/files/a.png)'));
    const imgs = [...el.querySelectorAll('img')].map((i) => i.getAttribute('src'));
    expect(imgs).toEqual(['/files/a.png']);
    const links = [...el.querySelectorAll('a.remote-img')];
    expect(links.map((a) => a.textContent)).toEqual(['이미지: 원격', '이미지: 프로토콜 없음']);
    expect(links[0].getAttribute('href')).toBe('https://example.invalid/x.png');
    expect(links[0].getAttribute('rel')).toContain('noopener');
  });

  it('shows a picture at the width written after its name', () => {
    const el = dom(renderMarkdown('![사진|320](/files/a.png) ![그냥](/files/b.png) ![원격|300](https://example.invalid/x.png)'));
    const imgs = [...el.querySelectorAll('img')].map((i) => [i.getAttribute('alt'), i.getAttribute('width')]);
    expect(imgs).toEqual([['사진', '320'], ['그냥', null]]);
    expect(el.querySelector('a.remote-img')?.textContent).toBe('이미지: 원격');
  });

  it('a javascript: image address gives neither an image nor a link to it', () => {
    const el = dom(renderMarkdown('![x](javascript:alert(1))'));
    expect(el.querySelector('img')).toBeNull();
    for (const a of el.querySelectorAll('a')) expect(a.getAttribute('href') ?? '').not.toMatch(/^\s*javascript:/i);
  });

  it('shows task list items as boxes instead of the literal [ ]', () => {
    const el = dom(renderMarkdown('- [ ] 할 일\n- [x] 한 일\n- 그냥 항목'));
    const items = [...el.querySelectorAll('li')];
    expect(items.map((li) => li.className)).toEqual(['task', 'task done', '']);
    expect(el.querySelectorAll('.task-box')).toHaveLength(2);
    expect(items[0].textContent).not.toContain('[ ]');
    expect(items[1].textContent).toContain('한 일');
    expect(items[1].textContent).not.toContain('[x]');
    expect(el.querySelector('input')).toBeNull();
  });

  it('cannot break out of the wiki link attribute', () => {
    const el = dom(renderMarkdown('[["><img src=x onerror=alert(1)>]]'));
    expect(el.querySelector('img')).toBeNull();
    expect(el.querySelector('a.wikilink')?.getAttribute('data-wiki')).toBe('"><img src=x onerror=alert(1)>');
  });
});

describe('wikiTargets', () => {
  it('lists distinct targets', () => {
    expect(wikiTargets('[[가]] [[나|라벨]] [[가]] [[ ]]')).toEqual(['가', '나']);
  });
});
