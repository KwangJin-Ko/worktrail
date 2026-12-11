// Loads the markdown chunk (markdown-it + DOMPurify) on first use and keeps a sync handle after that.
type Mod = typeof import('./markdown');

let mod: Mod | null = null;
let pending: Promise<Mod> | null = null;

export function loadMarkdown(): Promise<Mod> {
  if (mod) return Promise.resolve(mod);
  pending ??= import('./markdown').then((m) => {
    mod = m;
    return m;
  });
  return pending;
}

/** Rendered HTML if the chunk is already loaded, otherwise null. */
export function renderMarkdownSync(source: string): string | null {
  return mod ? mod.renderMarkdown(source) : null;
}
