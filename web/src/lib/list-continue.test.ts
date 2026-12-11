import { describe, expect, it } from 'vitest';
import { listContinuation } from './list-continue';

describe('listContinuation', () => {
  it('continues bullet lists with the same marker and indent', () => {
    expect(listContinuation('- 한 일')).toEqual({ kind: 'insert', text: '\n- ' });
    expect(listContinuation('  * 들여쓴 항목')).toEqual({ kind: 'insert', text: '\n  * ' });
  });
  it('increments ordered lists', () => {
    expect(listContinuation('1. 첫째')).toEqual({ kind: 'insert', text: '\n2. ' });
    expect(listContinuation('9) 아홉째')).toEqual({ kind: 'insert', text: '\n10) ' });
  });
  it('continues task lists unchecked', () => {
    expect(listContinuation('- [x] 끝낸 일')).toEqual({ kind: 'insert', text: '\n- [ ] ' });
  });
  it('ends the list on an empty item', () => {
    expect(listContinuation('- ')).toEqual({ kind: 'clear' });
    expect(listContinuation('  2. ')).toEqual({ kind: 'clear' });
    expect(listContinuation('- [ ] ')).toEqual({ kind: 'clear' });
  });
  it('ignores ordinary lines', () => {
    expect(listContinuation('그냥 문장')).toBeNull();
    expect(listContinuation('-바로붙음')).toBeNull();
    expect(listContinuation('## 제목')).toBeNull();
  });
});
