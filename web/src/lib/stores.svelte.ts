// App-wide reactive state: session, theme, toasts, tag/project lookups.
import { api, errorText } from './api';
import type { Me, Project, Tag } from './types';

// ---- session ----
export const session = $state<{ status: 'loading' | 'authed' | 'anon'; me: Me | null }>({
  status: 'loading',
  me: null,
});

/** Owner time zone; falls back to the design default until /me has loaded. */
export function tz(): string {
  return session.me?.tz ?? 'Asia/Seoul';
}
export function dayBoundaryHour(): number {
  return session.me?.day_boundary_hour ?? 4;
}

export async function loadSession(): Promise<void> {
  try {
    session.me = await api.me(true);
    session.status = 'authed';
  } catch {
    session.me = null;
    session.status = 'anon';
  }
}

// ---- theme ----
export type ThemeChoice = 'system' | 'light' | 'dark';
const THEME_KEY = 'worktrail.theme';

function readThemeChoice(): ThemeChoice {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'light' || v === 'dark') return v;
  } catch {
    /* storage unavailable */
  }
  return 'system';
}

const mq = typeof matchMedia !== 'undefined' ? matchMedia('(prefers-color-scheme: dark)') : null;

export const theme = $state<{ choice: ThemeChoice; systemDark: boolean }>({
  choice: typeof localStorage !== 'undefined' ? readThemeChoice() : 'system',
  systemDark: mq?.matches ?? false,
});

export function isDark(): boolean {
  return theme.choice === 'dark' || (theme.choice === 'system' && theme.systemDark);
}

export function applyTheme(): void {
  const root = document.documentElement;
  if (theme.choice === 'system') delete root.dataset.theme;
  else root.dataset.theme = theme.choice;
  // The status bar of a phone takes the colour of the theme chosen here, not of the system's.
  for (const meta of document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]')) {
    const dark = theme.choice === 'system' ? meta.media.includes('dark') : theme.choice === 'dark';
    meta.content = dark ? '#16181a' : '#f4f3ef';
  }
}

export function setTheme(choice: ThemeChoice): void {
  theme.choice = choice;
  try {
    if (choice === 'system') localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, choice);
  } catch {
    /* storage unavailable */
  }
  applyTheme();
}

export function initTheme(): void {
  applyTheme();
  mq?.addEventListener('change', (e) => {
    theme.systemDark = e.matches;
  });
}

// ---- toasts ----
export interface Toast {
  id: number;
  kind: 'info' | 'error';
  text: string;
  /** Optional follow-up such as "undo". */
  action?: { label: string; run: () => void };
}
export const toasts = $state<{ list: Toast[] }>({ list: [] });
let toastSeq = 0;

export function toast(text: string, kind: Toast['kind'] = 'info', ms = 4000, action?: Toast['action']): void {
  const id = ++toastSeq;
  toasts.list.push({ id, kind, text, action });
  setTimeout(() => dismissToast(id), kind === 'error' || action ? ms * 2 : ms);
}
export function toastError(e: unknown, prefix = ''): void {
  toast((prefix ? prefix + ' ' : '') + errorText(e), 'error');
}
export function dismissToast(id: number): void {
  const i = toasts.list.findIndex((t) => t.id === id);
  if (i >= 0) toasts.list.splice(i, 1);
}

// ---- lookups (tag and project names for autocomplete and filters) ----
export const lookups = $state<{ tags: Tag[]; projects: Project[]; loaded: boolean }>({
  tags: [],
  projects: [],
  loaded: false,
});
let lookupsPromise: Promise<void> | null = null;

export function loadLookups(force = false): Promise<void> {
  if (lookupsPromise && !force) return lookupsPromise;
  lookupsPromise = Promise.all([api.tags(), api.projects()])
    .then(([tags, projects]) => {
      // The server keeps tags that no item uses any more (count 0); they are noise in pickers.
      lookups.tags = tags.filter((t) => t.count > 0);
      // Pickers want real names with something in them, by name (the server lists by recent activity,
      // with the no-project group and capture-only names included).
      lookups.projects = projects.filter((p) => p.name !== '' && p.count > 0).sort((a, b) => a.name.localeCompare(b.name));
      lookups.loaded = true;
    })
    .catch(() => {
      // Autocomplete is a convenience; views still work without it.
      lookupsPromise = null;
    });
  return lookupsPromise;
}

// ---- command palette ----
export const palette = $state<{ open: boolean }>({ open: false });
