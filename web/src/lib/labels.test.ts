import { describe, expect, it } from 'vitest';
import { TASK_STATUS_LABEL, WORK_STATES, WORK_STATE_LABEL, isWorkState, itemHref, originOf } from './labels';

describe('originOf', () => {
  it('separates automatic, hand-edited and manual entries', () => {
    expect(originOf({ source: 'claude_code', locked_fields: [] }).label).toBe('자동 생성');
    const edited = originOf({ source: 'claude_code', locked_fields: ['body_md', 'tags'] });
    expect(edited.label).toBe('직접 수정');
    expect(edited.title).toContain('본문, 태그');
    expect(originOf({ source: 'manual', locked_fields: [] }).label).toBe('직접 작성');
  });
});

describe('itemHref', () => {
  it('opens each kind in its own view', () => {
    expect(itemHref({ id: 'A', kind: 'page', local_date: null, start_at: null })).toBe('/pages/A');
    expect(itemHref({ id: 'A', kind: 'task', local_date: null, start_at: null })).toBe('/gantt?task=A');
    expect(itemHref({ id: 'A', kind: 'entry', local_date: '2026-12-09', start_at: null })).toBe('/journal/2026-12-09?item=A');
    expect(itemHref({ id: 'A', kind: 'day', local_date: '2026-12-09', start_at: null })).toBe('/journal/2026-12-09');
    expect(itemHref({ id: 'A', kind: 'block', local_date: null, start_at: '2026-12-09T01:00:00Z' })).toBe(
      '/timetable?item=A&at=2026-12-09T01%3A00%3A00Z',
    );
  });
});

describe('work states', () => {
  it('lists the board columns in order, with labels', () => {
    expect(WORK_STATES).toEqual(['planning', 'todo', 'doing', 'ops', 'done', 'cancelled']);
    expect(WORK_STATES.map((s) => WORK_STATE_LABEL[s])).toEqual(['기획', '대기', '진행 중', '운영', '완료', '취소']);
  });
  it('uses the same words for a task status', () => {
    expect(TASK_STATUS_LABEL.todo).toBe(WORK_STATE_LABEL.todo);
  });
  it('tells a state from anything else', () => {
    expect(isWorkState('doing')).toBe(true);
    expect(isWorkState('final')).toBe(false);
    expect(isWorkState(null)).toBe(false);
  });
});
