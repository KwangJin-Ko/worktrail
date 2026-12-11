import { describe, expect, it } from 'vitest';
import {
  agoText, boardHref, dayTitle, factChips, filterProjects, orderProjects, periodText, projectHref, projectOfParam, sessionPeriod, shortPath,
  weeklyActivity,
} from './projects';
import type { ProjectSummary } from './types';

const project = (name: string, extra: Partial<ProjectSummary> = {}): ProjectSummary => ({
  name, count: 3, root: null, sessions: 1, entries: 2, active_minutes: 60, first_at: null, last_at: null, capture_state: null,
  work_states: { planning: 0, todo: 0, doing: 0, ops: 0, done: 0, cancelled: 0 }, last_title: null, ...extra,
});

describe('project links', () => {
  it('encodes names and uses ~none for the group without a project', () => {
    expect(projectHref('my app/x')).toBe('/projects/my%20app%2Fx');
    expect(projectHref('')).toBe('/projects/~none');
    expect(projectOfParam('~none')).toBe('');
    expect(projectOfParam('blog')).toBe('blog');
    expect(boardHref('한글 프로젝트')).toBe('/board?project=%ED%95%9C%EA%B8%80%20%ED%94%84%EB%A1%9C%EC%A0%9D%ED%8A%B8');
    expect(boardHref('')).toBe('/board');
  });
});

describe('shortPath', () => {
  it('hides the home folder and the middle of a long path', () => {
    expect(shortPath('/home/owner/work/blog-engine')).toBe('~/work/blog-engine');
    expect(shortPath('/home/owner/a/b/c/d/e')).toBe('…/c/d/e');
    expect(shortPath('C:\\Users\\me\\src\\app')).toBe('~\\src\\app');
    expect(shortPath('/srv/app')).toBe('/srv/app');
    expect(shortPath(null)).toBe('');
  });
});

describe('periods', () => {
  const tz = 'Asia/Seoul';
  it('shows one day, a span, and years when it is not this year', () => {
    expect(periodText('2026-11-18T01:00:00Z', '2026-11-18T05:00:00Z', tz, 2026)).toBe('11/18');
    expect(periodText('2026-11-18T01:00:00Z', '2026-11-24T05:00:00Z', tz, 2026)).toBe('11/18–11/24');
    expect(periodText('2025-12-30T01:00:00Z', '2026-01-02T05:00:00Z', tz, 2026)).toBe('2025.12.30–2026.1.2');
    expect(periodText(null, null, tz, 2026)).toBe('');
  });
  it('describes a session', () => {
    const s = { first_at: '2026-11-18T01:00:00Z', last_at: '2026-11-24T05:00:00Z', days: ['a', 'b', 'c', 'd', 'e'], active_minutes: 380 };
    expect(sessionPeriod(s, tz, 2026)).toBe('11/18–11/24 · 5일 · 활동 6시간 20분');
    expect(sessionPeriod({ ...s, last_at: s.first_at, days: ['a'], active_minutes: 40 }, tz, 2026)).toBe('11/18 · 활동 40분');
  });
  it('says how long ago a day was', () => {
    expect(agoText('2026-12-10', '2026-12-10')).toBe('오늘');
    expect(agoText('2026-12-09', '2026-12-10')).toBe('어제');
    expect(agoText('2026-12-01', '2026-12-10')).toBe('9일 전');
    expect(agoText('2026-11-10', '2026-12-10')).toBe('4주 전');
    expect(agoText('2026-08-10', '2026-12-10')).toBe('4달 전');
    expect(agoText('2024-08-10', '2026-12-10')).toBe('2년 전');
  });
});

describe('weeklyActivity', () => {
  it('counts active days per project in 7-day buckets that end today', () => {
    const day = (date: string, projects: string[]) => ({ date, entry_count: 1, active_minutes: 10, projects, trivial_count: 0 });
    const map = weeklyActivity(
      [day('2026-12-10', ['a', 'b']), day('2026-12-04', ['a']), day('2026-12-03', ['a']), day('2026-11-20', ['b']), day('2026-09-01', ['a'])],
      '2026-12-10',
      4,
    );
    expect(map.get('a')).toEqual([0, 0, 1, 2]);
    expect(map.get('b')).toEqual([0, 1, 0, 1]);
  });
});

describe('project list', () => {
  const list = [
    project('', { last_at: '2026-12-09T00:00:00Z' }),
    project('idle', { count: 0, capture_state: 'off' }),
    project('old', { last_at: '2026-10-01T00:00:00Z', root: '/home/o/work/old', last_title: '백업 스크립트' }),
    project('new', { last_at: '2026-12-01T00:00:00Z' }),
  ];
  it('orders by recent activity with the no-project group and empty names last', () => {
    expect(orderProjects(list).map((p) => p.name)).toEqual(['new', 'old', '', 'idle']);
  });
  it('filters by name, folder and last title', () => {
    expect(filterProjects(list, 'work').map((p) => p.name)).toEqual(['old']);
    expect(filterProjects(list, '백업').map((p) => p.name)).toEqual(['old']);
    expect(filterProjects(list, '없음').map((p) => p.name)).toEqual(['']);
    expect(filterProjects(list, '').length).toBe(4);
  });
});

describe('factChips', () => {
  it('leaves zero counts out and marks test results', () => {
    expect(factChips({ prompts: 2, files: 3, commands: 0, tests_passed: 4, tests_failed: 1, commits: 0 })).toEqual([
      { text: '파일 3', cls: '' },
      { text: '테스트 통과 4', cls: 'ok' },
      { text: '테스트 실패 1', cls: 'fail' },
      { text: '요청 2', cls: '' },
    ]);
  });
});

describe('dayTitle', () => {
  it('drops the repeated session title', () => {
    expect(dayTitle('검색 개선 · 두 글자 검색어 처리', '검색 개선', 1)).toBe('두 글자 검색어 처리');
    expect(dayTitle('검색 개선 (3일차)', '검색 개선', 2)).toBe('3일차');
    expect(dayTitle('검색 개선', '검색 개선', 0)).toBe('1일차');
    expect(dayTitle('다른 제목', '검색 개선', 0)).toBe('다른 제목');
    expect(dayTitle('제목', null, 0)).toBe('제목');
  });
});
