// @vitest-environment jsdom
// Round-trip safety of the WYSIWYG editor: what is stored is Markdown, and opening or editing a
// document must not rewrite the parts nobody touched. The bodies are the shapes the demo data has.
import { afterEach, describe, expect, it } from 'vitest';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import { createWysiwyg, type WysiwygHandle } from './editor';

const PAGE = `# workspace 설계 메모

## 한 줄 요약

모든 것이 \`item\` 테이블 한 곳에 있고, 일지·타임테이블·간트는 같은 테이블에 대한 질의 셋이다.

## 일지 한 칸의 두 층

| 층 | 누가 쓰나 | 내용 |
|---|---|---|
| 사실(\`facts\`) | 기계 | 활동 구간, 수정 파일, 명령, 테스트, 커밋 |
| 서술(\`body_md\`) | Claude, 사람이 수정 가능 | 요약, 한 일, 최종 선택과 이유, 테스트, 남은 일 |

## 로그인 처리

\`handle_login\` 은 \`auth.rs\` 에 있다. 비밀번호는 argon2id, 세션 값은 SHA-256 해시만 저장한다.

\`\`\`sql
-- 하루 일지: 그 날짜의 칸을 시작 시간순으로
SELECT * FROM item
WHERE kind IN ('entry', 'day') AND local_date = '2026-12-09' AND deleted_at IS NULL
ORDER BY start_at;
\`\`\`

## 아직 정하지 않은 것

- [ ] 마크다운 내보내기 폴더 구조
- [x] 스냅샷 백업 주기

검색 관련 내용은 [[한국어 검색 메모 (샘플)]] 에 따로 정리했다. 회의 기록은 [[주간 회의록 (샘플)|회의록]] 참고.
`;

const ENTRY = `## 요약

간트 API와 의존 관계 순환 검사

## 한 일

- 태스크, 연결된 세션, 실제 시간 합계를 한 번에 반환
- \`depends_on\` 링크를 추가할 때 재귀 질의로 순환 검사

## 최종 선택과 이유

- **순환이면 409 \`cycle\`** — 화면이 의존선을 되돌리고 이유를 보여줄 수 있다

## 테스트

- \`cargo test -p workspace-server gantt\` — 통과 (test result: ok. 4 passed; 0 failed)

## 남은 일

- 부모·자식 관계의 순환 검사
> 직접 덧붙인 메모(샘플): 순환 검사는 태스크가 수천 개가 되면 느려질 수 있으니 나중에 한 번 재 보자.
`;

// Things a stricter serializer would rewrite: other bullet and emphasis marks, a setext heading,
// tight and loose lists, hard breaks, escapes, a tilde, an indented code block, a rule, raw HTML,
// a nested list, a link with a title, an image, a table with alignment, CRLF-free trailing spaces.
const ODD = `Setext 제목
===========

* 별표 목록
* _밑줄 강조_ 와 __굵게__

+ 더하기 목록

  느슨한 항목의 둘째 문단

1) 괄호 번호
2) 둘째
   - 안쪽 목록
     계속되는 줄

줄 끝 공백 두 개  
다음 줄\\
역슬래시 줄바꿈

2~4개, 1 * 2 * 3, a_b_c, \\*별표 아님\\*, <b>HTML</b>

    들여쓴 코드

***

~~~text
물결 울타리
~~~

| 왼쪽 | 가운데 | 오른쪽 |
|:-----|:------:|-------:|
| a    |   b    |      c |

[링크](https://example.invalid/a "제목") ![그림](/files/a.png) <https://example.invalid/b>

[[위키 링크]] 와 [[제목|표시]] 그리고 \`[[코드 안]]\`
`;

let handle: WysiwygHandle | null = null;
let changes: string[] = [];

async function open(value: string): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  changes = [];
  handle = await createWysiwyg(root, { value, onChange: (md) => changes.push(md) });
  return handle;
}

afterEach(async () => {
  await handle?.destroy();
  handle = null;
  document.body.innerHTML = '';
});

/** Position at the end of the first textblock inside the top-level block with this index. */
function endOfBlock(doc: ProseNode, index: number): number {
  let offset = 0;
  for (let i = 0; i < index; i++) offset += doc.child(i).nodeSize;
  const block = doc.child(index);
  if (block.isTextblock) return offset + 1 + block.content.size;
  let found = -1;
  block.descendants((node, pos) => {
    if (found < 0 && node.isTextblock) found = offset + 1 + pos + 1 + node.content.size;
    return found < 0;
  });
  return found;
}

function typeAt(h: WysiwygHandle, pos: number, text: string): void {
  h.view.dispatch(h.view.state.tr.insertText(text, pos));
  h.flush();
}

/** The top-level blocks of a Markdown text, as source slices (split on blank lines outside fences). */
function chunks(md: string): string[] {
  const out: string[] = [];
  let cur: string[] = [];
  let fence = false;
  for (const line of md.split('\n')) {
    if (/^(```|~~~)/.test(line)) fence = !fence;
    if (!fence && line.trim() === '') {
      if (cur.length) out.push(cur.join('\n'));
      cur = [];
    } else cur.push(line);
  }
  if (cur.length) out.push(cur.join('\n'));
  return out;
}

describe('opening without typing', () => {
  for (const [name, body] of [['a page', PAGE], ['a journal entry', ENTRY], ['unusual Markdown', ODD], ['an empty body', ''], ['no final newline', '한 줄'], ['blank lines around', '\n\n가\n\n\n나\n\n\n']] as const) {
    it(`returns ${name} byte for byte and reports no change`, async () => {
      const h = await open(body);
      h.flush();
      expect(h.getMarkdown()).toBe(body);
      expect(changes).toEqual([]);
    });
  }

  it('reports no change when only the selection moves or the editor gets focus', async () => {
    const h = await open(PAGE);
    h.focus();
    const { state } = h.view;
    h.view.dispatch(state.tr.setSelection((state.selection.constructor as typeof import('@milkdown/kit/prose/state').Selection).atEnd(state.doc)));
    h.flush();
    expect(changes).toEqual([]);
    expect(h.getMarkdown()).toBe(PAGE);
  });

  it('setMarkdown from outside is not reported back as an edit', async () => {
    const h = await open(PAGE);
    h.setMarkdown(ENTRY);
    h.flush();
    expect(changes).toEqual([]);
    expect(h.getMarkdown()).toBe(ENTRY);
  });
});

describe('editing one block', () => {
  for (const [name, body] of [['page', PAGE], ['journal entry', ENTRY], ['unusual Markdown', ODD]] as const) {
    it(`${name}: every other block keeps its exact source text, and undoing the edit restores the original`, async () => {
      const h = await open(body);
      const before = chunks(body);
      const blocks = h.view.state.doc.childCount;
      let edited = 0;
      for (let i = 0; i < blocks; i++) {
        const pos = endOfBlock(h.view.state.doc, i);
        if (pos < 0) continue; // a rule, an HTML block: nothing to type into
        typeAt(h, pos, '가나');
        const after = h.getMarkdown();
        expect(after).not.toBe(body);
        expect(after).toContain('가나');
        // Every source block except the edited one is still there verbatim. (A list item that holds
        // two paragraphs is one block in the editor but two blank-line separated pieces of source.)
        const kept = before.filter((c) => after.includes(c)).length;
        expect(before.length - kept, `block ${i}: ${before.length - kept} source blocks were rewritten`).toBeLessThanOrEqual(2);
        h.view.dispatch(h.view.state.tr.delete(pos, pos + 2));
        h.flush();
        expect(h.getMarkdown(), `block ${i}: removing the edit`).toBe(body);
        edited++;
      }
      expect(edited).toBeGreaterThan(5);
    });
  }

  it('a paragraph edit changes exactly that line of a page', async () => {
    const h = await open(PAGE);
    typeAt(h, endOfBlock(h.view.state.doc, 2), ' 한 문단만 고친다.');
    const a = PAGE.split('\n');
    const b = h.getMarkdown().split('\n');
    expect(b).toHaveLength(a.length);
    const changed = a.map((line, i) => (line === b[i] ? -1 : i)).filter((i) => i >= 0);
    expect(changed).toEqual([4]);
    expect(b[4]).toBe(`${a[4]} 한 문단만 고친다.`);
    expect(changes.at(-1)).toBe(h.getMarkdown());
  });

  it('keeps the table, the code fence, the task list and the wiki links of a page that was edited elsewhere', async () => {
    const h = await open(PAGE);
    typeAt(h, endOfBlock(h.view.state.doc, 0), ' (수정)');
    const md = h.getMarkdown();
    expect(md).toContain('# workspace 설계 메모 (수정)\n');
    expect(md).toContain('|---|---|---|');
    expect(md).toContain("```sql\n-- 하루 일지: 그 날짜의 칸을 시작 시간순으로\nSELECT * FROM item\nWHERE kind IN ('entry', 'day')");
    expect(md).toContain('- [ ] 마크다운 내보내기 폴더 구조\n- [x] 스냅샷 백업 주기');
    expect(md).toContain('[[한국어 검색 메모 (샘플)]]');
    expect(md).toContain('[[주간 회의록 (샘플)|회의록]]');
    expect(md).not.toContain('\\[');
  });

  it('keeps the five section headings of a journal entry when a list item is added', async () => {
    const h = await open(ENTRY);
    const doc = h.view.state.doc;
    // "한 일" is the 4th block (heading, paragraph, heading, list)
    typeAt(h, endOfBlock(doc, 3), ' 그리고 하나 더');
    const md = h.getMarkdown();
    for (const heading of ['## 요약', '## 한 일', '## 최종 선택과 이유', '## 테스트', '## 남은 일']) {
      expect(md.split('\n').filter((l) => l === heading)).toHaveLength(1);
    }
    const a = ENTRY.split('\n');
    const b = md.split('\n');
    expect(a.filter((l, i) => l !== b[i])).toEqual(['- 태스크, 연결된 세션, 실제 시간 합계를 한 번에 반환']);
  });
});

describe('wiki links', () => {
  it('are link nodes in the editor, with the label of [[제목|표시]]', async () => {
    const h = await open('앞 [[위키 링크]] 가운데 [[제목|표시]] 뒤\n');
    const links = [...h.view.dom.querySelectorAll('a.wikilink')];
    expect(links.map((a) => a.textContent)).toEqual(['위키 링크', '표시']);
    expect(links.map((a) => a.getAttribute('data-wiki'))).toEqual(['위키 링크', '제목']);
    expect(links[1].getAttribute('href')).toBe(`/pages?title=${encodeURIComponent('제목')}`);
  });

  it('are written back unescaped when their paragraph is edited', async () => {
    const h = await open('앞 [[위키 링크]] 가운데 [[제목|표시]] 뒤\n');
    typeAt(h, endOfBlock(h.view.state.doc, 0), ' 끝');
    expect(h.getMarkdown()).toBe('앞 [[위키 링크]] 가운데 [[제목|표시]] 뒤 끝\n');
  });

  it('inside code stay code, and brackets that are not links are left alone when untouched', async () => {
    const src = '`[[코드]]` 와 [대괄호] 와 [[ ]] 와 [[열린\n\n다른 문단\n';
    const h = await open(src);
    expect(h.view.dom.querySelectorAll('a.wikilink')).toHaveLength(0);
    typeAt(h, endOfBlock(h.view.state.doc, 1), '!');
    expect(h.getMarkdown()).toBe('`[[코드]]` 와 [대괄호] 와 [[ ]] 와 [[열린\n\n다른 문단!\n');
  });

  it('known titles decide which links are marked as missing', async () => {
    const root = document.createElement('div');
    document.body.append(root);
    handle = await createWysiwyg(root, { value: '[[있는 문서]] [[없는 문서]]\n', onChange: () => {}, knownTitles: new Set(['있는 문서']) });
    const missing = [...handle.view.dom.querySelectorAll('a.wikilink.missing')].map((a) => a.textContent);
    expect(missing).toEqual(['없는 문서']);
    handle.setKnownTitles(new Set(['있는 문서', '없는 문서']));
    expect(handle.view.dom.querySelectorAll('a.wikilink.missing')).toHaveLength(0);
  });
});

describe('what an edited block is written as', () => {
  const cases: [string, string, string][] = [
    ['a task list', '- [ ] 하나\n- [x] 둘\n', '- [ ] 하나!\n- [x] 둘\n'],
    ['a lone tilde', '~~취소~~ 그리고 2~4개\n', '~~취소~~ 그리고 2~4개!\n'],
    ['bold, italic and code', '**굵게** *기울임* `코드`\n', '**굵게** *기울임* `코드`!\n'],
    ['a fenced code block', '```rs\nfn main() {}\n```\n', '```rs\nfn main() {}!\n```\n'],
    ['a quote', '> 인용\n', '> 인용!\n'],
    ['an ordered list', '1. 하나\n2. 둘\n', '1. 하나!\n2. 둘\n'],
    ['a link', '[글](https://example.invalid/a)\n', '[글](https://example.invalid/a)!\n'],
  ];
  for (const [name, src, want] of cases) {
    it(name, async () => {
      const h = await open(src);
      typeAt(h, endOfBlock(h.view.state.doc, 0), '!');
      expect(h.getMarkdown()).toBe(want);
    });
  }

  it('a table keeps its cells (the delimiter row is normalised)', async () => {
    const h = await open('| 가 | 나 |\n|---|---|\n| 1 | 2 |\n');
    typeAt(h, endOfBlock(h.view.state.doc, 0), '!');
    const lines = h.getMarkdown().trimEnd().split('\n');
    expect(lines[0]).toBe('| 가! | 나 |');
    expect(lines[1]).toMatch(/^\|[ :-]+\|[ :-]+\|$/);
    expect(lines[2]).toBe('| 1 | 2 |');
  });

  it('an empty list item does not break saving', async () => {
    const h = await open('- [ ] 하나\n');
    const { state } = h.view;
    const end = endOfBlock(state.doc, 0);
    h.view.dispatch(state.tr.split(end, 2));
    h.flush();
    expect(h.getMarkdown()).toMatch(/^- \[ \] 하나\n- \[ \] ?\n$/);
  });
});

describe('picture width', () => {
  it('shows the stored width, keeps the text as written and writes a new width into the alt text', async () => {
    const h = await open('앞 ![사진|320](/files/a.png) 뒤 ![아이콘](/files/b.png)\n');
    const imgs = [...h.view.dom.querySelectorAll<HTMLImageElement>('img[src]')];
    expect(imgs.map((i) => [i.getAttribute('alt'), i.style.width])).toEqual([['사진', '320px'], ['아이콘', '']]);
    expect(h.view.dom.querySelectorAll('.ws-img-handle')).toHaveLength(4);
    expect(h.getMarkdown()).toBe('앞 ![사진|320](/files/a.png) 뒤 ![아이콘](/files/b.png)\n');
    let at = -1;
    h.view.state.doc.descendants((n, pos) => {
      if (n.type.name === 'image' && at < 0) at = pos;
    });
    const node = h.view.state.doc.nodeAt(at)!;
    h.view.dispatch(h.view.state.tr.setNodeMarkup(at, undefined, { ...node.attrs, width: 200 }));
    h.flush();
    expect(h.getMarkdown()).toBe('앞 ![사진|200](/files/a.png) 뒤 ![아이콘](/files/b.png)\n');
    expect(h.view.dom.querySelector('img')!.style.width).toBe('200px');
    h.view.dispatch(h.view.state.tr.setNodeMarkup(at, undefined, { ...node.attrs, width: null }));
    h.flush();
    expect(h.getMarkdown()).toBe('앞 ![사진](/files/a.png) 뒤 ![아이콘](/files/b.png)\n');
  });

  it('an icon and a remote picture get no handles', async () => {
    const h = await open('![:웃음:](/files/i.png) ![원격|300](https://example.invalid/x.png)\n');
    expect(h.view.dom.querySelector('.ws-img')).toBeNull();
    expect(h.view.dom.querySelector('.img-chip')?.textContent).toBe('이미지: 원격');
    expect(h.getMarkdown()).toBe('![:웃음:](/files/i.png) ![원격|300](https://example.invalid/x.png)\n');
  });
});

describe('unsafe content', () => {
  it('a remote image is not turned into an <img>, a local one is', async () => {
    const h = await open('![원격](https://example.invalid/x.png) ![로컬](/files/a.png)\n');
    const imgs = [...h.view.dom.querySelectorAll('img[src]')].map((i) => i.getAttribute('src'));
    expect(imgs).toEqual(['/files/a.png']);
    expect(h.view.dom.querySelector('.img-chip')?.textContent).toBe('이미지: 원격');
    typeAt(h, endOfBlock(h.view.state.doc, 0), '!');
    expect(h.getMarkdown()).toBe('![원격](https://example.invalid/x.png) ![로컬](/files/a.png)!\n');
  });

  it('raw HTML stays text', async () => {
    const h = await open('<script>alert(1)</script>\n\n문단 <img src=x onerror=alert(1)> 끝\n');
    expect(h.view.dom.querySelector('script')).toBeNull();
    expect(h.view.dom.querySelector('img[src]')).toBeNull();
    expect(h.getMarkdown()).toBe('<script>alert(1)</script>\n\n문단 <img src=x onerror=alert(1)> 끝\n');
  });

  it('a javascript: link has no usable href in the editor and is stored as written', async () => {
    const src = '[위험](javascript:alert(1)) [정상](https://example.invalid/)\n';
    const h = await open(src);
    const hrefs = [...h.view.dom.querySelectorAll('a')].map((a) => a.getAttribute('href') ?? '');
    for (const href of hrefs) expect(href).not.toMatch(/^\s*(javascript|data|vbscript):/i);
    expect(hrefs).toContain('https://example.invalid/'); // Ctrl+click opens this one
    expect(h.getMarkdown()).toBe(src);
  });
});
