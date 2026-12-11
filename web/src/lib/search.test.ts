import { describe, expect, it } from 'vitest';
import { EMPTY_FILTERS, filtersFromQuery, filtersToQueryString, groupByDay, hasCriteria } from './search';
import type { SearchResult } from './types';

function result(id: string, local_date: string | null, date = local_date ?? '2026-12-09'): SearchResult {
  const at = '2026-12-09T03:00:00.000Z';
  return {
    snippet: '',
    date,
    item: {
      id, kind: 'entry', title: id, parent_id: null, start_at: null, end_at: null, all_day: false, local_date,
      status: null, progress: null, project: null, tags: [], props: {}, pending_md: null, source: 'manual',
      source_ref: null, locked_fields: [], sort_key: null, work_state: null, work_state_at: null, created_at: at, updated_at: at, deleted_at: null,
    },
  };
}

describe('search filters and the URL', () => {
  it('round-trips through the query string', () => {
    const f = { ...EMPTY_FILTERS, q: '회의 록', kind: 'entry' as const, tag: '샘플', from: '2026-12-01' };
    const qs = filtersToQueryString(f);
    expect(filtersFromQuery(new URLSearchParams(qs))).toEqual(f);
  });
  it('drops values it does not know', () => {
    const f = filtersFromQuery(new URLSearchParams('kind=evil&source=x&from=yesterday&q=a'));
    expect(f).toEqual({ ...EMPTY_FILTERS, q: 'a' });
  });
  it('knows when there is nothing to search for', () => {
    expect(hasCriteria(EMPTY_FILTERS)).toBe(false);
    expect(hasCriteria({ ...EMPTY_FILTERS, q: '  ' })).toBe(false);
    expect(hasCriteria({ ...EMPTY_FILTERS, tag: '버그' })).toBe(true);
    expect(filtersToQueryString(EMPTY_FILTERS)).toBe('');
  });
});

describe('groupByDay', () => {
  it('groups by the day the server reports, newest first, keeping rank order inside a day', () => {
    const groups = groupByDay([result('a', '2026-12-08'), result('b', '2026-12-09'), result('c', '2026-12-08')]);
    expect(groups.map((g) => g.date)).toEqual(['2026-12-09', '2026-12-08']);
    expect(groups[1].results.map((r) => r.item.id)).toEqual(['a', 'c']);
  });
  it('files an item without a journal day under result.date (the server derives it from updated_at)', () => {
    // A page has no local_date; the server says which day it belongs to and the UI does not recompute it.
    const groups = groupByDay([result('p', null, '2026-12-08'), result('e', '2026-12-08')]);
    expect(groups).toHaveLength(1);
    expect(groups[0].date).toBe('2026-12-08');
    expect(groups[0].results.map((r) => r.item.id)).toEqual(['p', 'e']);
  });
});
