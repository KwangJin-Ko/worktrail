// Project view helpers: links, short paths, periods and the weekly activity strip. Pure functions.
import type { CaptureState, JournalDaySummary, ProjectSummary, SessionSummary } from './types';
import { fmtMinutes, parseDateStr, toWall } from './time';

/** Path segment that stands for "items without a project" (docs/api-v1.md). */
export const NO_PROJECT = '~none';

export function projectHref(name: string): string {
  return `/projects/${name === '' ? NO_PROJECT : encodeURIComponent(name)}`;
}
/** The project a /projects/:name parameter means. */
export function projectOfParam(param: string): string {
  return param === NO_PROJECT ? '' : param;
}
export function projectLabel(name: string): string {
  return name === '' ? '프로젝트 없음' : name;
}
export function boardHref(name: string): string {
  return name === '' ? '/board' : `/board?project=${encodeURIComponent(name)}`;
}

export const CAPTURE_LABEL: Record<CaptureState, { label: string; title: string }> = {
  on: { label: '기록 중', title: '이 폴더에서 하는 세션을 기록합니다' },
  off: { label: '기록 꺼짐', title: '이 폴더의 세션은 기록하지 않습니다' },
  pending: { label: '기록 승인 대기', title: '이 폴더를 기록할지 아직 정하지 않았습니다' },
};

/** "~/work/blog-engine", or "…/roles/backup/tasks" when it is long: the home folder and the middle are cut. */
export function shortPath(path: string | null, keep = 3): string {
  if (!path) return '';
  const sep = path.includes('\\') && !path.includes('/') ? '\\' : '/';
  let p = path.replace(/^\/(?:home|Users)\/[^/]+/, '~').replace(/^[A-Za-z]:\\Users\\[^\\]+/, '~');
  const parts = p.split(sep).filter((s, i) => s !== '' || i === 0);
  if (parts.length > keep + 1) p = ['…', ...parts.slice(-keep)].join(sep);
  return p;
}

function md(iso: string, tz: string, withYear: boolean): string {
  const w = toWall(iso, tz);
  return withYear ? `${w.y}.${w.m}.${w.d}` : `${w.m}/${w.d}`;
}
/** "11/18–11/24", "11/18", or with years when the span is not inside `nowYear`. */
export function periodText(first: string | null, last: string | null, tz: string, nowYear: number): string {
  if (!first && !last) return '';
  const a = first ?? last!;
  const b = last ?? first!;
  const years = toWall(a, tz).y !== nowYear || toWall(b, tz).y !== nowYear;
  const x = md(a, tz, years);
  const y = md(b, tz, years);
  return x === y ? x : `${x}–${y}`;
}
/** "11/18–11/24 · 5일 · 활동 6시간 20분" */
export function sessionPeriod(s: Pick<SessionSummary, 'first_at' | 'last_at' | 'days' | 'active_minutes'>, tz: string, nowYear: number): string {
  const parts = [periodText(s.first_at, s.last_at, tz, nowYear)];
  if (s.days.length > 1) parts.push(`${s.days.length}일`);
  parts.push(`활동 ${fmtMinutes(s.active_minutes)}`);
  return parts.filter(Boolean).join(' · ');
}

function dayNumber(dateStr: string): number {
  const p = parseDateStr(dateStr);
  return p ? Math.floor(Date.UTC(p.y, p.m - 1, p.d) / 86400000) : NaN;
}
/** "오늘", "어제", "5일 전", "3주 전", "2달 전", "1년 전" between two journal dates. */
export function agoText(dateStr: string, today: string): string {
  const d = dayNumber(today) - dayNumber(dateStr);
  if (!Number.isFinite(d)) return '';
  if (d <= 0) return '오늘';
  if (d === 1) return '어제';
  if (d < 14) return `${d}일 전`;
  if (d < 60) return `${Math.floor(d / 7)}주 전`;
  if (d < 365) return `${Math.floor(d / 30)}달 전`;
  return `${Math.floor(d / 365)}년 전`;
}

/**
 * Days with activity per week for each project, oldest week first. A week is the 7 days ending on
 * `today`, the 7 before that, and so on (so the last cell is always "this week so far").
 */
export function weeklyActivity(days: readonly JournalDaySummary[], today: string, weeks: number): Map<string, number[]> {
  const out = new Map<string, number[]>();
  const t = dayNumber(today);
  for (const day of days) {
    const back = Math.floor((t - dayNumber(day.date)) / 7);
    if (!(back >= 0 && back < weeks)) continue;
    for (const name of day.projects) {
      let row = out.get(name);
      if (!row) out.set(name, (row = new Array<number>(weeks).fill(0)));
      row[weeks - 1 - back] += 1;
    }
  }
  return out;
}

/** List order: by latest activity; the no-project group and names without any item go last. */
export function orderProjects(list: readonly ProjectSummary[]): ProjectSummary[] {
  const rank = (p: ProjectSummary) => (p.count === 0 ? 2 : p.name === '' ? 1 : 0);
  return [...list].sort((a, b) => rank(a) - rank(b) || (b.last_at ?? '').localeCompare(a.last_at ?? '') || a.name.localeCompare(b.name));
}
export function filterProjects(list: readonly ProjectSummary[], text: string): ProjectSummary[] {
  const words = text.normalize('NFC').toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...list];
  return list.filter((p) => {
    const hay = [projectLabel(p.name), p.root ?? '', p.last_title ?? ''].join('\n').normalize('NFC').toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** Fact chips of a session; zero counts are left out. */
export function factChips(c: SessionSummary['counts']): { text: string; cls: string }[] {
  const out: { text: string; cls: string }[] = [];
  if (c.files) out.push({ text: `파일 ${c.files}`, cls: '' });
  if (c.commands) out.push({ text: `명령 ${c.commands}`, cls: '' });
  if (c.tests_passed) out.push({ text: `테스트 통과 ${c.tests_passed}`, cls: 'ok' });
  if (c.tests_failed) out.push({ text: `테스트 실패 ${c.tests_failed}`, cls: 'fail' });
  if (c.commits) out.push({ text: `커밋 ${c.commits}`, cls: '' });
  if (c.prompts) out.push({ text: `요청 ${c.prompts}`, cls: '' });
  return out;
}

/**
 * What to call one day of a session inside the session's own list: the entry title without the
 * session title it repeats ("<session> · <first prompt>", "<session> (2일차)"), or "N일차".
 */
export function dayTitle(entryTitle: string, sessionTitle: string | null, index: number): string {
  let t = entryTitle.trim();
  const s = (sessionTitle ?? '').trim();
  if (s && t.startsWith(s)) t = t.slice(s.length).replace(/^[\s·:\-–—]+/, '').trim();
  const nth = /^\((\d+일차)\)$/.exec(t);
  if (nth) return nth[1];
  return t || `${index + 1}일차`;
}
