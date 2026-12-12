// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { formatTableSizes, parseTableSizes } from './table-sizes';
import { renderMarkdown } from './markdown';

describe('sizes of a table', () => {
  it('are read from and written as a comment line', () => {
    expect(parseTableSizes('<!-- table-size cols=120,-,240 rows=-,60 -->')).toEqual({ cols: [120, null, 240], rows: [null, 60] });
    expect(parseTableSizes('<!-- table-size rows=40 -->')).toEqual({ cols: [], rows: [40] });
    expect(parseTableSizes('<!-- 다른 주석 -->')).toBeNull();
    expect(parseTableSizes('<!-- table-size cols=5,99999 -->')).toEqual({ cols: [null, null], rows: [] });
    expect(formatTableSizes({ cols: [120, null, 240, null], rows: [null, 60] })).toBe('<!-- table-size cols=120,-,240 rows=-,60 -->');
    expect(formatTableSizes({ cols: [null], rows: [] })).toBe('');
  });
  it('size the table that is read, and the line is not shown', () => {
    const el = Object.assign(document.createElement('div'), {
      innerHTML: renderMarkdown('| 가 | 나 |\n|---|---|\n| 1 | 2 |\n\n<!-- table-size cols=120,240 rows=-,60 -->\n\n뒤 문단'),
    });
    expect([...el.querySelectorAll('th')].map((th) => th.getAttribute('width'))).toEqual(['120', '240']);
    expect([...el.querySelectorAll('tr')].map((tr) => tr.getAttribute('height'))).toEqual([null, '60']);
    expect(el.textContent).not.toContain('table-size');
    expect(el.textContent).toContain('뒤 문단');
  });
});
