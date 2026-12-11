import { describe, expect, it } from 'vitest';
import { quoteKind, splitQuoteMarker } from './quote-kinds';

describe('kinds of a quote', () => {
  it('reads the first line that names a kind', () => {
    expect(splitQuoteMarker('[!NOTE]\n본문')).toEqual({ kind: 'note', rest: '본문' });
    expect(splitQuoteMarker('[!caution]  \r\n본문\n둘째')).toEqual({ kind: 'caution', rest: '본문\n둘째' });
    expect(splitQuoteMarker('[!WARNING]')).toEqual({ kind: 'warning', rest: '' });
    expect(splitQuoteMarker('[!MESSAGE]\n가')).toEqual({ kind: 'message', rest: '가' });
    expect(splitQuoteMarker('[!SLACK]\n가')?.kind).toBe('message');
  });
  it('leaves other text alone', () => {
    expect(splitQuoteMarker('[!NOTE] 같은 줄의 글')).toBeNull();
    expect(splitQuoteMarker('[!TIP]\n본문')).toBeNull();
    expect(splitQuoteMarker('본문 [!NOTE]')).toBeNull();
  });
  it('knows its kinds', () => {
    expect(quoteKind('note')).toBe('note');
    expect(quoteKind('tip')).toBe('');
    expect(quoteKind(undefined)).toBe('');
  });
});
