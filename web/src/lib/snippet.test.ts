import { describe, expect, it } from 'vitest';
import { cleanSnippet, escapeHtml, snippetToHtml, snippetToText } from './snippet';

describe('snippetToHtml', () => {
  it('turns the markers into <mark>', () => {
    expect(snippetToHtml('오늘 \u0001회의록\u0002 정리')).toBe('오늘 <mark>회의록</mark> 정리');
  });
  it('escapes markup from the server text, inside and outside matches', () => {
    expect(snippetToHtml('<img src=x onerror=alert(1)> \u0001<b>&"\u0002')).toBe(
      '&lt;img src=x onerror=alert(1)&gt; <mark>&lt;b&gt;&amp;&quot;</mark>',
    );
  });
  it('never emits unbalanced tags', () => {
    expect(snippetToHtml('a\u0001b')).toBe('a<mark>b</mark>');
    expect(snippetToHtml('a\u0002b')).toBe('ab');
    expect(snippetToHtml('\u0001\u0001x\u0002\u0002')).toBe('<mark>x</mark>');
  });
  it('handles text without markers', () => {
    expect(snippetToHtml("it's")).toBe('it&#39;s');
    expect(snippetToHtml('')).toBe('');
  });
});

describe('helpers', () => {
  it('escapes the five characters', () => {
    expect(escapeHtml(`<a href="x">'&'</a>`)).toBe('&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;');
  });
  it('strips markers for plain text', () => {
    expect(snippetToText('a\u0001b\u0002c')).toBe('abc');
  });
});

describe('cleanSnippet', () => {
  const S = '\u0001';
  const E = '\u0002';

  it('takes heading marks out and joins the sections', () => {
    expect(cleanSnippet('## 요약 로그인 흐름을 고쳤다. ## 한 일 - 쿠키 속성 - 세션 만료 ## 남은 일 - 문서')).toBe(
      '로그인 흐름을 고쳤다. · 한 일 · 쿠키 속성 · 세션 만료 · 남은 일 · 문서',
    );
    // the server keeps one space per line break, so blank lines arrive as several spaces
    expect(cleanSnippet('# 회의록   주간 회의 기록을   모아 둔다.')).toBe('회의록 주간 회의 기록을 모아 둔다.');
  });

  it('drops a leading summary that only repeats the title', () => {
    const body = '## 요약 수집 엔드포인트와 접기 ## 한 일 - `POST /ingest` 를 만들었다';
    expect(cleanSnippet(body, '수집 엔드포인트와 접기')).toBe('한 일 · POST /ingest 를 만들었다');
    expect(cleanSnippet('# 회의록 주간 회의 기록', '회의록')).toBe('회의록 주간 회의 기록');
    expect(cleanSnippet('# 회의록 - 일지 화면 우선 - 간트는 M5로', '회의록')).toBe('일지 화면 우선 · 간트는 M5로');
    // a summary that merely starts with the title is a sentence of its own
    expect(cleanSnippet('## 요약 접기 로직 작업을 했다.', '접기 로직')).toBe('접기 로직 작업을 했다.');
    // the only match is the reason the row is shown, so it stays
    expect(cleanSnippet(`## 요약 수집 ${S}엔드포인트${E}와 접기 ## 한 일 - 끝`, '수집 엔드포인트와 접기')).toBe(
      `수집 ${S}엔드포인트${E}와 접기 · 한 일 · 끝`,
    );
    expect(cleanSnippet(`한국어 ${S}검색${E}`, '한국어 검색')).toBe(`한국어 ${S}검색${E}`);
    // ... but not when the match shows again further on
    expect(cleanSnippet(`${S}회의${E}록 # ${S}회의${E}록 - 주간 ${S}회의${E} 기록`, '회의록')).toBe(`주간 ${S}회의${E} 기록`);
    // '요약' in the middle of the text is an ordinary word
    expect(cleanSnippet('…회의 요약 을 적었다')).toBe('…회의 요약 을 적었다');
  });

  it('removes code marks, bold, links and wiki links but keeps their text', () => {
    expect(cleanSnippet('`item` 테이블과 FTS5 `trigram` 색인')).toBe('item 테이블과 FTS5 trigram 색인');
    expect(cleanSnippet('실행: ```sh cargo test -p server ``` 12개 통과')).toBe('실행: cargo test -p server 12개 통과');
    expect(cleanSnippet('다음 주는 **한국어 검색**부터, ~~간트~~ 는 나중')).toBe('다음 주는 한국어 검색부터, 간트 는 나중');
    expect(cleanSnippet('참고: [[검색 설계]] 와 [[workspace 로드맵|로드맵]]')).toBe('참고: 검색 설계 와 로드맵');
    expect(cleanSnippet('- [SQLite FTS5](https://www.sqlite.org/fts5.html) - ![그림](a.png) - [x] 끝난 일')).toBe(
      'SQLite FTS5 · 그림 · 끝난 일',
    );
    expect(cleanSnippet('앞 문단 --- 뒤 문단')).toBe('앞 문단 · 뒤 문단');
  });

  it('copes with marks the snippet window cut in half', () => {
    expect(cleanSnippet('…설계]] 를 보고 [[검색…')).toBe('…설계 를 보고 검색…');
    expect(cleanSnippet('…끝났다. ##…')).toBe('…끝났다.…');
    expect(cleanSnippet('… - 첫째 - 둘째 ## 남…')).toBe('…첫째 · 둘째 · 남…');
    expect(cleanSnippet('…- 첫째 - 둘째')).toBe('…첫째 · 둘째');
    expect(cleanSnippet('…## 한 일 - 첫째')).toBe('…한 일 · 첫째');
    expect(cleanSnippet('…--- 다음')).toBe('…다음');
  });

  it('leaves text that only looks like Markdown', () => {
    expect(cleanSnippet('src/**/*.ts 와 tests/**/*.ts')).toBe('src/**/*.ts 와 tests/**/*.ts');
    expect(cleanSnippet('__init__.py 에서 handlers[name](req) 호출, C# 과 issue #12')).toBe(
      '__init__.py 에서 handlers[name](req) 호출, C# 과 issue #12',
    );
    expect(cleanSnippet('curl -X POST -- --nocapture, 3 - 5 개, a > b | c')).toBe('curl -X POST -- --nocapture, 3 - 5 개, a > b | c');
    expect(cleanSnippet('')).toBe('');
    expect(cleanSnippet('그냥 글')).toBe('그냥 글');
  });

  it('keeps the highlight when the markers sit inside the marks it removes', () => {
    expect(cleanSnippet(`**${S}한국어${E} 검색**부터`)).toBe(`${S}한국어${E} 검색부터`);
    expect(cleanSnippet(`*${S}*한국어 검색*${E}*부터`)).toBe(`${S}한국어 검색${E}부터`);
    expect(cleanSnippet(`[[${S}검색${E} 설계]] 와 \`${S}trigram${E}\``)).toBe(`${S}검색${E} 설계 와 ${S}trigram${E}`);
    expect(cleanSnippet(`${S}## 한${E} 일 - 끝`)).toBe(`${S}한${E} 일 · 끝`);
    // a match that covers a section break is split around the separator, never left open
    expect(cleanSnippet(`가 ${S}나 ## 다${E} 라`)).toBe(`가 ${S}나${E} · ${S}다${E} 라`);
    // a match that was entirely Markdown marks disappears with them
    expect(cleanSnippet(`${S}##${E} 제목 ${S}\`\`\`${E}`)).toBe('제목');
  });

  it('always gives balanced markers, whatever comes in', () => {
    for (const raw of [`a${S}b`, `a${E}b${S}`, `${S}${S}x${E}${E}`, `${E}## x ${S}- y`, `**${S}a**${E}`, `[[a${S}]]b${E}`]) {
      const out = cleanSnippet(raw);
      let depth = 0;
      for (const ch of out) {
        if (ch === S) depth += 1;
        if (ch === E) depth -= 1;
        expect(depth === 0 || depth === 1).toBe(true);
      }
      expect(depth).toBe(0);
    }
  });

  it('never lets server text become markup', () => {
    const raw = `## 요약 <img src=x onerror=alert(1)> **<b>굵게</b>** [[<script>${S}alert${E}(1)</script>]] [x](javascript:alert(1)) \`<i>\``;
    const html = snippetToHtml(cleanSnippet(raw));
    expect(html).toBe(
      '&lt;img src=x onerror=alert(1)&gt; &lt;b&gt;굵게&lt;/b&gt; &lt;script&gt;<mark>alert</mark>(1)&lt;/script&gt; x &lt;i&gt;',
    );
    // the only tags are the <mark> pairs this module writes
    expect(html.replace(/<\/?mark>/g, '')).not.toMatch(/[<>]/);
    // the separator used while cleaning cannot be smuggled in
    expect(cleanSnippet('a\u0003b')).toBe('a b');
  });
});

describe('entities the editor wrote', () => {
  it('shows the character, not its code', () => {
    expect(cleanSnippet('개요 &#x20;해당 \u0001문서\u0002 A&amp;B')).toBe('개요 해당 \u0001문서\u0002 A&B');
  });
  it('drops one the window cut in half and keeps an ordinary ampersand', () => {
    expect(cleanSnippet('중요하다. &#x2…')).toBe('중요하다.…');
    expect(cleanSnippet('AT&T')).toBe('AT&T');
  });
  it('cannot smuggle markup or markers in', () => {
    expect(snippetToHtml(cleanSnippet('&lt;img src=x&gt; &#1;x&#2;'))).toBe('&lt;img src=x&gt; x');
  });
});
