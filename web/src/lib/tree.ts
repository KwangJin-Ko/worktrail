// Page tree helpers (pure, so they can be tested without the DOM).

export interface TreeSource {
  id: string;
  parent_id: string | null;
  title: string;
  sort_key: number | null;
  created_at: string;
}

export interface TreeNode<T extends TreeSource> {
  item: T;
  depth: number;
  children: TreeNode<T>[];
}

/** Order among siblings: sort_key (items without one last), then oldest first. */
export function order<T extends TreeSource>(a: T, b: T): number {
  const ka = a.sort_key ?? Number.MAX_SAFE_INTEGER;
  const kb = b.sort_key ?? Number.MAX_SAFE_INTEGER;
  if (ka !== kb) return ka - kb;
  return a.created_at < b.created_at ? -1 : a.created_at > b.created_at ? 1 : 0;
}

/** Build a forest. Items whose parent is missing (deleted, filtered out) become roots, so nothing is lost. */
export function buildTree<T extends TreeSource>(items: T[]): TreeNode<T>[] {
  const ids = new Set(items.map((i) => i.id));
  const byParent = new Map<string | null, T[]>();
  for (const it of items) {
    const parent = it.parent_id && ids.has(it.parent_id) && it.parent_id !== it.id ? it.parent_id : null;
    const list = byParent.get(parent);
    if (list) list.push(it);
    else byParent.set(parent, [it]);
  }
  const seen = new Set<string>();
  const build = (parent: string | null, depth: number): TreeNode<T>[] =>
    (byParent.get(parent) ?? [])
      .slice()
      .sort(order)
      .filter((it) => !seen.has(it.id))
      .map((it) => {
        seen.add(it.id);
        return { item: it, depth, children: build(it.id, depth + 1) };
      });
  const roots = build(null, 0);
  // Anything left is part of a parent cycle in the data; surface it at the top instead of hiding it.
  for (const it of items) {
    if (!seen.has(it.id)) {
      seen.add(it.id);
      roots.push({ item: it, depth: 0, children: build(it.id, 1) });
    }
  }
  return roots;
}

/** Depth-first list of the nodes that are visible given the expanded set. */
export function flattenTree<T extends TreeSource>(nodes: TreeNode<T>[], expanded: ReadonlySet<string>): TreeNode<T>[] {
  const out: TreeNode<T>[] = [];
  const walk = (list: TreeNode<T>[]) => {
    for (const n of list) {
      out.push(n);
      if (n.children.length > 0 && expanded.has(n.item.id)) walk(n.children);
    }
  };
  walk(nodes);
  return out;
}

/** Ids of the item and everything below it. */
export function subtreeIds<T extends TreeSource>(items: T[], rootId: string): Set<string> {
  const out = new Set<string>([rootId]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const it of items) {
      if (it.parent_id && out.has(it.parent_id) && !out.has(it.id)) {
        out.add(it.id);
        grew = true;
      }
    }
  }
  return out;
}

/** A page may move under `targetParent` unless that is itself or one of its descendants. */
export function canMove<T extends TreeSource>(items: T[], id: string, targetParent: string | null): boolean {
  if (targetParent === null) return true;
  return !subtreeIds(items, id).has(targetParent);
}

/** Ancestors of an item, nearest first. */
export function ancestorIds<T extends TreeSource>(items: T[], id: string): string[] {
  const byId = new Map(items.map((i) => [i.id, i]));
  const out: string[] = [];
  let cur = byId.get(id)?.parent_id ?? null;
  while (cur && byId.has(cur) && !out.includes(cur)) {
    out.push(cur);
    cur = byId.get(cur)!.parent_id;
  }
  return out;
}

/** The children of `parentId` (null = top level) in tree order, without `exceptId`. */
export function siblingsOf<T extends TreeSource>(items: T[], parentId: string | null, exceptId?: string): T[] {
  const ids = new Set(items.map((i) => i.id));
  return items
    .filter((i) => i.id !== exceptId && ((i.parent_id && ids.has(i.parent_id) ? i.parent_id : null) === parentId))
    .sort(order);
}

/** Which part of a row a drop at `y` means: its upper edge, its lower edge, or the row itself (as a child). */
export function dropZone(top: number, height: number, y: number): 'before' | 'after' | 'inside' {
  const rel = height > 0 ? (y - top) / height : 0.5;
  return rel < 1 / 3 ? 'before' : rel > 2 / 3 ? 'after' : 'inside';
}

export interface TrashRow<T> {
  item: T;
  /** Documents below it that went to the trash with it and come back with it. */
  below: number;
}
/**
 * What the trash shows, newest first: one row per deletion. The server gives everything deleted
 * together the same `deleted_at` and restores it together, so only the top of each group is a row.
 */
export function trashRows<T extends TreeSource & { deleted_at: string | null }>(items: T[]): TrashRow<T>[] {
  const gone = new Map(items.filter((i) => i.deleted_at).map((i) => [i.id, i]));
  const withParent = (i: T): T | null => {
    const up = i.parent_id ? gone.get(i.parent_id) : undefined;
    return up && up.deleted_at === i.deleted_at ? up : null;
  };
  const below = new Map<string, number>();
  const tops: T[] = [];
  for (const it of gone.values()) {
    let top = it;
    for (let up = withParent(top), hops = 0; up && hops < gone.size; up = withParent(top), hops++) top = up;
    if (top === it) tops.push(it);
    else below.set(top.id, (below.get(top.id) ?? 0) + 1);
  }
  return tops
    .sort((a, b) => ((a.deleted_at ?? '') < (b.deleted_at ?? '') ? 1 : -1))
    .map((item) => ({ item, below: below.get(item.id) ?? 0 }));
}
