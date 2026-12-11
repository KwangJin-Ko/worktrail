// Board (보드) helpers: column order, where a dropped card lands, and the text filter.
// Pure functions so the rules can be tested without a browser.
import type { ItemLite, WorkState } from './types';

export type BoardCard = Pick<ItemLite, 'id' | 'sort_key' | 'work_state_at'>;
export interface KeyChange {
  id: string;
  sort_key: number;
}

/** Column order, as the server sends it: sort_key ascending (cards without one last), then newest state change first. */
export function compareCards(a: BoardCard, b: BoardCard): number {
  if (a.sort_key !== b.sort_key) {
    if (a.sort_key === null) return 1;
    if (b.sort_key === null) return -1;
    return a.sort_key - b.sort_key;
  }
  return (b.work_state_at ?? '').localeCompare(a.work_state_at ?? '');
}

/**
 * The sort_key writes that put `moved` at `index` of `column` (the target column WITHOUT the moved card).
 * Usually that is one key for the moved card, or nothing at all. Only when the card lands below cards that
 * have no key yet (or the neighbours' keys leave no room) the cards above it are numbered as well.
 * `arriving` says the card changes state with this move: the server stamps work_state_at then, which
 * already puts a card without a key above the other cards without one.
 */
export function planDrop(column: readonly BoardCard[], moved: BoardCard, index: number, arriving: boolean): KeyChange[] {
  const i = Math.max(0, Math.min(index, column.length));
  const prev = column[i - 1];
  const next = column[i];
  const own = moved.sort_key;
  const set = (k: number): KeyChange[] => (k === own ? [] : [{ id: moved.id, sort_key: k }]);

  if (!prev || prev.sort_key !== null) {
    const lo = prev ? (prev.sort_key as number) : -Infinity;
    const hi = next && next.sort_key !== null ? next.sort_key : Infinity;
    if (own !== null && lo < own && own < hi) return [];
    if (own === null && !prev && (!next || (next.sort_key === null && arriving))) return [];
    if (lo === -Infinity && hi === Infinity) return set(0);
    if (lo === -Infinity) return set(hi - 1);
    if (hi === Infinity) return set(lo + 1);
    const mid = (lo + hi) / 2;
    if (lo < mid && mid < hi) return set(mid);
  }

  // Number the cards from the top down to the moved card (and any keyed card after it).
  const final = [...column.slice(0, i), moved, ...column.slice(i)];
  let last = i;
  final.forEach((c, j) => {
    if (c.sort_key !== null && j > last) last = j;
  });
  const changes: KeyChange[] = [];
  for (let j = 0; j <= last; j += 1) {
    if (final[j].sort_key !== j + 1) changes.push({ id: final[j].id, sort_key: j + 1 });
  }
  return changes;
}

/** Index a card dropped at `y` takes among cards whose vertical centres are `centres` (top to bottom). */
export function dropIndex(centres: readonly number[], y: number): number {
  let i = 0;
  while (i < centres.length && y > centres[i]) i += 1;
  return i;
}

/** The text filter of the board: every word must be in the title, the project or a tag. */
export function matchesText(item: Pick<ItemLite, 'title' | 'project' | 'tags'>, text: string): boolean {
  const words = text.normalize('NFC').toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const hay = [item.title, item.project ?? '', ...item.tags].join('\n').normalize('NFC').toLowerCase();
  return words.every((w) => hay.includes(w));
}

/** The neighbour column for a keyboard move; null at either end. */
export function neighbourState(states: readonly WorkState[], from: WorkState, step: -1 | 1): WorkState | null {
  const i = states.indexOf(from) + step;
  return i >= 0 && i < states.length ? states[i] : null;
}
