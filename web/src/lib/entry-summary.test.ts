import { describe, expect, it } from 'vitest';
import { bodyForDisplay, entryOutline, plainInline } from './entry-summary';

const AUTO = `## 요약

간트 API와 의존 관계 순환 검사

## 한 일

- \`GET /api/v1/gantt\` 가 태스크와 연결된 세션을 함께 반환
- \`depends_on\` 링크를 추가할 때 재귀 질의로 순환 검사

## 최종 선택과 이유

- **순환이면 409 \`cycle\`** — 화면이 의존선을 되돌리고 이유를 보여줄 수 있다

## 테스트

- \`cargo test\` — 통과

## 남은 일

- 부모·자식 관계의 순환 검사
- [x] 끝난 일
- [ ] [[workspace 설계 메모 (샘플)|설계 메모]] 갱신
`;

describe('entryOutline', () => {
  it('skips a summary that repeats the title and takes the decision instead', () => {
    const o = entryOutline(AUTO, '간트 API와 의존 관계 순환 검사');
    expect(o.line).toBe('순환이면 409 cycle — 화면이 의존선을 되돌리고 이유를 보여줄 수 있다');
    expect(o.remaining).toBe(2);
  });
  it('uses the summary when it says more than the title', () => {
    expect(entryOutline(AUTO, '간트 작업').line).toBe('간트 API와 의존 관계 순환 검사');
  });
  it('ignores punctuation and spacing when comparing with the title', () => {
    expect(entryOutline('## 요약\n\n주간  회의.\n', '주간 회의').line).toBe('');
  });
  it('reads a body without sections', () => {
    expect(entryOutline('baseURL 은 **절대 경로** 링크에 쓰입니다.\n\n둘째 줄', '질문').line).toBe('baseURL 은 절대 경로 링크에 쓰입니다.');
  });
  it('does not read code fences or table rules as text', () => {
    const o = entryOutline('```sh\nrm -rf x\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n', '제목');
    expect(o.line).toBe('a · b');
  });
  it('is empty for an empty body', () => {
    expect(entryOutline('', '제목')).toEqual({ line: '', remaining: 0 });
  });
});

describe('plainInline', () => {
  it('removes marks and keeps link text', () => {
    expect(plainInline('**굵게** `code` [[문서|표시]] [[제목]] [글](https://x.y) ~~취소~~')).toBe('굵게 code 표시 제목 글 취소');
  });
  it('leaves code-like brackets alone', () => {
    expect(plainInline('handlers[name](req) src/**/*.ts')).toBe('handlers[name](req) src/**/*.ts');
  });
});

describe('bodyForDisplay', () => {
  it('drops a leading 요약 that equals the title', () => {
    const shown = bodyForDisplay(AUTO, '간트 API와 의존 관계 순환 검사');
    expect(shown.startsWith('## 한 일')).toBe(true);
    expect(shown).toContain('## 남은 일');
  });
  it('keeps a 요약 that says something else', () => {
    expect(bodyForDisplay(AUTO, '다른 제목')).toBe(AUTO);
  });
  it('keeps a body that is only the summary', () => {
    expect(bodyForDisplay('## 요약\n\n제목\n', '제목')).toBe('');
    expect(bodyForDisplay('그냥 본문', '그냥 본문')).toBe('그냥 본문');
  });
});
