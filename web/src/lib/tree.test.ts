import { describe, expect, it } from 'vitest';
import { ancestorIds, buildTree, canMove, flattenTree, subtreeIds, trashRows, type TreeSource } from './tree';

const item = (id: string, parent_id: string | null, sort_key: number | null = null, created_at = id): TreeSource => ({
  id, parent_id, title: id, sort_key, created_at,
});

const pages = [item('a', null, 2), item('b', null, 1), item('a1', 'a', 2), item('a2', 'a', 1), item('a1x', 'a1')];

describe('buildTree', () => {
  it('nests by parent and orders by sort_key then created_at', () => {
    const tree = buildTree(pages);
    expect(tree.map((n) => n.item.id)).toEqual(['b', 'a']);
    expect(tree[1].children.map((n) => n.item.id)).toEqual(['a2', 'a1']);
    expect(tree[1].children[1].children[0].depth).toBe(2);
  });
  it('keeps orphans and parent cycles visible at the top', () => {
    const tree = buildTree([item('x', 'gone'), item('p', 'q'), item('q', 'p'), item('self', 'self')]);
    const ids = flattenTree(tree, new Set(['p', 'q'])).map((n) => n.item.id).sort();
    expect(ids).toEqual(['p', 'q', 'self', 'x']);
  });
});

describe('flattenTree', () => {
  it('shows children only under expanded nodes', () => {
    const tree = buildTree(pages);
    expect(flattenTree(tree, new Set()).map((n) => n.item.id)).toEqual(['b', 'a']);
    expect(flattenTree(tree, new Set(['a'])).map((n) => n.item.id)).toEqual(['b', 'a', 'a2', 'a1']);
    expect(flattenTree(tree, new Set(['a', 'a1'])).map((n) => n.item.id)).toEqual(['b', 'a', 'a2', 'a1', 'a1x']);
  });
});

describe('moving', () => {
  it('refuses to move a page under itself or its descendants', () => {
    expect(canMove(pages, 'a', 'a')).toBe(false);
    expect(canMove(pages, 'a', 'a1x')).toBe(false);
    expect(canMove(pages, 'a1', 'b')).toBe(true);
    expect(canMove(pages, 'a', null)).toBe(true);
  });
  it('lists subtree and ancestors', () => {
    expect([...subtreeIds(pages, 'a')].sort()).toEqual(['a', 'a1', 'a1x', 'a2']);
    expect(ancestorIds(pages, 'a1x')).toEqual(['a1', 'a']);
    expect(ancestorIds(pages, 'b')).toEqual([]);
  });
});

import { dropZone, siblingsOf } from './tree';
describe('ordering siblings', () => {
  const p = (id: string, parent_id: string | null, sort_key: number | null, created_at: string) => ({ id, parent_id, title: id, sort_key, created_at });
  it('lists the children of a parent in tree order, without the moved one', () => {
    const items = [p('a', null, null, '1'), p('b', 'a', null, '3'), p('c', 'a', 2, '4'), p('d', 'a', null, '2'), p('e', 'gone', 1, '5')];
    expect(siblingsOf(items, 'a').map((i) => i.id)).toEqual(['c', 'd', 'b']);
    expect(siblingsOf(items, 'a', 'd').map((i) => i.id)).toEqual(['c', 'b']);
    expect(siblingsOf(items, null).map((i) => i.id)).toEqual(['e', 'a']);
  });
  it('reads the edges of a row as "between" and the middle as "into"', () => {
    expect(dropZone(100, 28, 103)).toBe('before');
    expect(dropZone(100, 28, 114)).toBe('inside');
    expect(dropZone(100, 28, 126)).toBe('after');
  });
});

describe('trashRows', () => {
  const gone = (id: string, parent_id: string | null, deleted_at: string | null) => ({ ...item(id, parent_id), deleted_at });
  it('shows one row per deletion, newest first, with what comes back with it', () => {
    const rows = trashRows([
      gone('live', null, null),
      gone('a', 'live', '2026-12-01T00:00:00.000Z'),
      gone('a1', 'a', '2026-12-01T00:00:00.000Z'),
      gone('a1x', 'a1', '2026-12-01T00:00:00.000Z'),
      // deleted on its own before its parent went: a row of its own
      gone('a2', 'a', '2026-11-30T00:00:00.000Z'),
      gone('b', null, '2026-12-02T00:00:00.000Z'),
    ]);
    expect(rows.map((r) => [r.item.id, r.below])).toEqual([['b', 0], ['a', 2], ['a2', 0]]);
  });
});
