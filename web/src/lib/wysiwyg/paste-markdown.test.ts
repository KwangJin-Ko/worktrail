// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { createWysiwyg, type WysiwygHandle } from './editor';
import { htmlHasStructure, looksLikeMarkdown, markdownOfPaste } from './paste-markdown';

const NOTE = `집 정리 체크리스트
- 이번 주말 대상, 거실과 주방 위주
- 가구 배치 변경은 최소화를 목표로 둠

- 거실 정리
  - 기존 : 책장, 소파, 테이블, 창가
  - 검토 : 수납장, 조명, 커튼, 화분 배치
     - 수납장 / 선반 : 벽에 고정할 수 있는지 확인해야함
         - 높이/깊이를 재는 방안
         - 자주 쓰는 물건 위주로 반복 정리
     - 조명 / 커튼 : 방마다 추가로 달아서, 확인하는 방안
         -  스탠드, 간접 조명 등 콘센트에 연결가능한 조명 활용방안 검토
            - 집에 보유중인 스탠드(안방, 서재) 우선 활용 검토
     - 화분 배치 : 위치 변경 필요할것으로 예상됨, 추가 검토 필요

- 주방
  - 식기, 양념 정리 -> OK
  - 냉장고 -> 정리함 활용 검토 필요
     - 단순 칸 나누기 문제없음.
      - 냉동실 재고 정리는 난이도가 높음
`;
/** What a messenger or note app puts beside the text: a paragraph per line, no structure. */
const flatHtml = (text: string) => text.split('\n').map((l) => `<p><span>${l.replace(/ /g, '&nbsp;')}</span></p>`).join('');

describe('deciding', () => {
  it('sees lists, headings, tables and fences, and leaves ordinary text alone', () => {
    expect(looksLikeMarkdown(NOTE)).toBe(true);
    expect(looksLikeMarkdown('# 제목\n본문')).toBe(true);
    expect(looksLikeMarkdown('| a | b |\n|---|---|\n| 1 | 2 |')).toBe(true);
    expect(looksLikeMarkdown('그냥 글\n두 번째 줄 - 중간의 줄표')).toBe(false);
    expect(looksLikeMarkdown('- 한 줄만')).toBe(false);
  });
  it('keeps HTML that has its own structure', () => {
    expect(htmlHasStructure('<ul><li>a</li></ul>')).toBe(true);
    expect(htmlHasStructure('<p><span>- a</span></p>')).toBe(false);
    expect(markdownOfPaste('- a\n- b', '<ul><li>a</li><li>b</li></ul>')).toBeNull();
    expect(markdownOfPaste('- a\n\t- b', '<p>- a</p>')).toBe('- a\n    - b');
  });
});

describe('pasting into the editor', () => {
  let handle: WysiwygHandle | undefined;
  afterEach(async () => {
    await handle?.destroy();
    handle = undefined;
    document.body.innerHTML = '';
  });
  async function paste(text: string, html: string): Promise<string> {
    const root = document.createElement('div');
    document.body.append(root);
    handle = await createWysiwyg(root, { value: '', onChange: () => {} });
    const view = handle.view;
    const event = { clipboardData: { getData: (t: string) => (t === 'text/plain' ? text : t === 'text/html' ? html : '') }, preventDefault() {} };
    const done = view.someProp('handlePaste', (f) => f(view, event as unknown as ClipboardEvent, view.state.doc.slice(0, 0)));
    expect(done).toBe(true);
    return handle.getMarkdown();
  }

  it('turns an outline with flat HTML beside it into nested lists', async () => {
    const md = await paste(NOTE, flatHtml(NOTE));
    expect(md).toContain('집 정리 체크리스트');
    expect(md).toMatch(/^- 거실 정리$/m);
    expect(md).toMatch(/^ {2}- 검토 : 수납장/m);
    expect(md).toMatch(/^ {4}- 수납장 \/ 선반/m);
    expect(md).toMatch(/^ {6}- 높이\/깊이를/m);
    expect(md).toMatch(/^ {8}- 집에 보유중인/m);
    expect(md).toMatch(/^ {4}- 냉동실 재고/m);
    expect(md).not.toContain('\\-');
    const view = handle!.view;
    expect(view.dom.querySelectorAll('ul ul ul ul').length).toBeGreaterThan(0);
  });
});

describe('pasting an address or a file', () => {
  let h: WysiwygHandle | undefined;
  afterEach(async () => {
    await h?.destroy();
    h = undefined;
    document.body.innerHTML = '';
  });
  const pasteInto = (view: WysiwygHandle['view'], data: { text?: string; files?: File[] }) => {
    const event = {
      clipboardData: { getData: (t: string) => (t === 'text/plain' ? (data.text ?? '') : ''), files: data.files ?? [] },
      preventDefault() {},
    };
    return view.someProp('handlePaste', (f) => f(view, event as unknown as ClipboardEvent, view.state.doc.slice(0, 0)));
  };
  it('writes a bare address as a short link', async () => {
    const root = document.createElement('div');
    document.body.append(root);
    h = await createWysiwyg(root, { value: '', onChange: () => {} });
    expect(pasteInto(h.view, { text: 'https://drive.google.com/drive/folders/1AbCd?usp=sharing' })).toBe(true);
    expect(h.getMarkdown().trim()).toBe('[폴더](https://drive.google.com/drive/folders/1AbCd?usp=sharing)');
    const a = h.view.dom.querySelector('a')!;
    expect(a.className).toBe('ext-link');
    expect(a.dataset.service).toBe('Drive');
  });
  it('stores a pasted file and writes a picture or a named link', async () => {
    const root = document.createElement('div');
    document.body.append(root);
    const id = '01M9FJNRGETCHRPWPWVRCRCW8K';
    h = await createWysiwyg(root, { value: '', onChange: () => {}, onUpload: async (f) => ({ url: `/files/${id}/${encodeURIComponent(f.name)}`, name: f.name }) });
    expect(pasteInto(h.view, { files: [new File(['x'], '발표.pptx'), new File(['x'], 'shot.png')] })).toBe(true);
    await new Promise((r) => setTimeout(r, 0));
    await new Promise((r) => setTimeout(r, 0));
    const md = h.getMarkdown();
    expect(md).toContain(`[발표.pptx](/files/${id}/%EB%B0%9C%ED%91%9C.pptx)`);
    expect(md).toContain(`![shot.png](/files/${id}/shot.png)`);
    const chip = h.view.dom.querySelector<HTMLAnchorElement>('a.file-chip')!;
    expect(chip.dataset.badge).toBe('PPT');
  });
});
