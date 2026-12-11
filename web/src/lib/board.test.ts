import { describe, expect, it } from 'vitest';
import { compareCards, dropIndex, matchesText, neighbourState, planDrop, type BoardCard } from './board';

const card = (id: string, sort_key: number | null, at = '2026-12-01T00:00:00.000Z'): BoardCard => ({ id, sort_key, work_state_at: at });

/** Apply the plan and return the ids in the order the server would then send them. */
function after(column: BoardCard[], moved: BoardCard, index: number, arriving: boolean): string[] {
  const all = [...column, arriving ? { ...moved, work_state_at: '2026-12-31T00:00:00.000Z' } : moved].map((c) => ({ ...c }));
  for (const ch of planDrop(column, moved, index, arriving)) all.find((c) => c.id === ch.id)!.sort_key = ch.sort_key;
  return all.sort(compareCards).map((c) => c.id);
}

describe('compareCards', () => {
  it('orders by sort_key, cards without one last, newest state change first among those', () => {
    const list = [card('old', null, '2026-12-01T00:00:00Z'), card('b', 2), card('new', null, '2026-12-05T00:00:00Z'), card('a', 1)];
    expect(list.sort(compareCards).map((c) => c.id)).toEqual(['a', 'b', 'new', 'old']);
  });
});

describe('planDrop', () => {
  const keyed = [card('a', 1), card('b', 2), card('c', 3)];
  const loose = [card('x', null, '2026-12-03T00:00:00Z'), card('y', null, '2026-12-02T00:00:00Z'), card('z', null, '2026-12-01T00:00:00Z')];

  it('writes one key between two keyed neighbours', () => {
    expect(planDrop(keyed, card('m', null), 1, true)).toEqual([{ id: 'm', sort_key: 1.5 }]);
    expect(planDrop(keyed, card('m', 9), 0, true)).toEqual([{ id: 'm', sort_key: 0 }]);
    expect(planDrop(keyed, card('m', null), 3, true)).toEqual([{ id: 'm', sort_key: 4 }]);
  });
  it('writes nothing when the card already sorts there', () => {
    expect(planDrop(keyed, card('m', 2.5), 2, true)).toEqual([]);
    expect(planDrop([], card('m', null), 0, true)).toEqual([]);
    expect(planDrop(loose, card('m', 7), 0, false)).toEqual([]);
    // Arriving on top of cards without keys: the fresh work_state_at is enough.
    expect(planDrop(loose, card('m', null), 0, true)).toEqual([]);
  });
  it('gives a key to a card moved to the top of its own unkeyed column', () => {
    expect(planDrop(loose.slice(0, 2), loose[2], 0, false)).toEqual([{ id: 'z', sort_key: 0 }]);
  });
  it('numbers the cards above when it lands below unkeyed ones', () => {
    expect(planDrop(loose, card('m', null), 2, true)).toEqual([
      { id: 'x', sort_key: 1 },
      { id: 'y', sort_key: 2 },
      { id: 'm', sort_key: 3 },
    ]);
    expect(planDrop([card('a', 5), ...loose], card('m', null), 2, true)).toEqual([
      { id: 'a', sort_key: 1 },
      { id: 'x', sort_key: 2 },
      { id: 'm', sort_key: 3 },
    ]);
  });
  it('renumbers when equal keys leave no room', () => {
    expect(planDrop([card('a', 1), card('b', 1)], card('m', null), 1, true)).toEqual([{ id: 'm', sort_key: 2 }, { id: 'b', sort_key: 3 }]);
  });
  it('always ends with the card at the wanted index', () => {
    const columns = [keyed, loose, [card('a', 1), ...loose], [card('a', 1), card('b', 1), ...loose.slice(0, 1)], []];
    for (const column of columns) {
      for (const moved of [card('m', null), card('m', 2), card('m', -4)]) {
        for (const arriving of [true, false]) {
          for (let i = 0; i <= column.length; i += 1) {
            const want = [...column.slice(0, i).map((c) => c.id), 'm', ...column.slice(i).map((c) => c.id)];
            expect(after(column, moved, i, arriving), `${JSON.stringify(column)} ${moved.sort_key} @${i} ${arriving}`).toEqual(want);
          }
        }
      }
    }
  });
});

describe('dropIndex', () => {
  it('counts the cards whose centre is above the pointer', () => {
    expect(dropIndex([], 50)).toBe(0);
    expect(dropIndex([100, 200, 300], 50)).toBe(0);
    expect(dropIndex([100, 200, 300], 150)).toBe(1);
    expect(dropIndex([100, 200, 300], 999)).toBe(3);
  });
});

describe('matchesText', () => {
  const item = { title: '한국어 검색 설계', project: 'workspace', tags: ['서버', 'FTS'] };
  it('looks in the title, the project and the tags, every word', () => {
    expect(matchesText(item, '')).toBe(true);
    expect(matchesText(item, '검색')).toBe(true);
    expect(matchesText(item, 'WORK fts')).toBe(true);
    expect(matchesText(item, '검색 화면')).toBe(false);
  });
});

describe('neighbourState', () => {
  const states = ['todo', 'doing', 'done', 'cancelled'] as const;
  it('steps left and right and stops at the ends', () => {
    expect(neighbourState(states, 'todo', 1)).toBe('doing');
    expect(neighbourState(states, 'todo', -1)).toBeNull();
    expect(neighbourState(states, 'cancelled', 1)).toBeNull();
    expect(neighbourState(states, 'done', -1)).toBe('doing');
  });
});
