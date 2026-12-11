// Search helpers shared by the search view and the Ctrl/Cmd+K palette.
import type { Kind, SearchParams, SearchResult, Source } from './types';

export interface SearchFilters {
  q: string;
  kind: Kind | '';
  tag: string;
  project: string;
  source: Source | '';
  from: string;
  to: string;
}

export const EMPTY_FILTERS: SearchFilters = { q: '', kind: '', tag: '', project: '', source: '', from: '', to: '' };

const KINDS = ['page', 'task', 'block', 'entry', 'day'];
const SOURCES = ['manual', 'claude_code', 'claude_chat', 'import'];
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

export function filtersFromQuery(query: URLSearchParams): SearchFilters {
  const kind = query.get('kind') ?? '';
  const source = query.get('source') ?? '';
  const from = query.get('from') ?? '';
  const to = query.get('to') ?? '';
  return {
    q: query.get('q') ?? '',
    kind: (KINDS.includes(kind) ? kind : '') as Kind | '',
    tag: query.get('tag') ?? '',
    project: query.get('project') ?? '',
    source: (SOURCES.includes(source) ? source : '') as Source | '',
    from: DATE_RE.test(from) ? from : '',
    to: DATE_RE.test(to) ? to : '',
  };
}

export function filtersToQueryString(f: SearchFilters): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(f)) {
    const value = k === 'q' ? String(v).trim() : String(v);
    if (value) sp.set(k, value);
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
}

export function filtersToParams(f: SearchFilters): SearchParams {
  return {
    q: f.q.normalize('NFC').trim(),
    kind: f.kind,
    tag: f.tag,
    project: f.project,
    source: f.source,
    from: f.from,
    to: f.to,
  };
}

export function hasCriteria(f: SearchFilters): boolean {
  return Object.values(f).some((v) => String(v).trim() !== '');
}

export interface DayGroup {
  date: string;
  results: SearchResult[];
}

/**
 * Group results by the day the server filed them under (`result.date`), newest day first; the
 * order inside a day stays as ranked by the server.
 */
export function groupByDay(results: SearchResult[]): DayGroup[] {
  const groups = new Map<string, SearchResult[]>();
  for (const r of results) {
    const date = r.date;
    const list = groups.get(date);
    if (list) list.push(r);
    else groups.set(date, [r]);
  }
  return [...groups.entries()]
    .sort((a, b) => (a[0] < b[0] ? 1 : a[0] > b[0] ? -1 : 0))
    .map(([date, list]) => ({ date, results: list }));
}
