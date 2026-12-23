// Minimal history router for the SPA routes named in docs/api-v1.md:
// / and /today, /login, /journal/:date?, /pages/:id?, /projects/:name?, /board, /timetable, /gantt, /search

export type RouteName = 'login' | 'today' | 'journal' | 'pages' | 'projects' | 'board' | 'timetable' | 'gantt' | 'search' | 'notfound';

export interface Route {
  name: RouteName;
  /** The optional path parameter (:date or :id), decoded. */
  param: string | null;
  query: URLSearchParams;
  path: string;
}

export function parseRoute(pathname: string, search = ''): Route {
  const segs = pathname.split('/').filter(Boolean).map((s) => {
    try {
      return decodeURIComponent(s);
    } catch {
      return s;
    }
  });
  const query = new URLSearchParams(search);
  const base = { query, path: pathname };
  if (segs.length === 0) return { name: 'today', param: null, ...base };
  const [head, param = null, ...rest] = segs;
  if (rest.length > 0) return { name: 'notfound', param: null, ...base };
  switch (head) {
    case 'login':
    case 'today':
    case 'board':
    case 'timetable':
    case 'gantt':
    case 'search':
      return param === null ? { name: head, param: null, ...base } : { name: 'notfound', param: null, ...base };
    case 'journal':
    case 'pages':
    case 'projects':
      return { name: head, param, ...base };
    default:
      return { name: 'notfound', param: null, ...base };
  }
}

/** Where to go after a successful login: the in-app path in ?next=, or the first screen. */
export function loginTarget(query: URLSearchParams): string {
  const next = query.get('next');
  // Only same-site paths: no scheme-relative URL, no backslash tricks, not the login page itself.
  if (next && next.startsWith('/') && !next.startsWith('//') && !next.includes('\\') && !next.startsWith('/login')) return next;
  return '/today';
}

const hasWindow = typeof window !== 'undefined';

export const router = $state<{ route: Route }>({
  route: hasWindow ? parseRoute(location.pathname, location.search) : parseRoute('/'),
});

function sync(): void {
  router.route = parseRoute(location.pathname, location.search);
}

export function navigate(to: string, opts: { replace?: boolean } = {}): void {
  if (!hasWindow) return;
  const current = location.pathname + location.search;
  if (to === current) return;
  if (opts.replace) history.replaceState(null, '', to);
  else history.pushState(null, '', to);
  sync();
}

/** Start listening to back/forward and to clicks on in-app links. Returns a cleanup function. */
export function startRouter(): () => void {
  const onPop = () => sync();
  const onClick = (e: MouseEvent) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = (e.target as Element | null)?.closest?.('a');
    if (!a) return;
    const href = a.getAttribute('href');
    if (!href || !href.startsWith('/') || href.startsWith('//')) return;
    if (href.startsWith('/api/')) return;
    if (a.target && a.target !== '_self') return;
    if (a.hasAttribute('download')) return;
    e.preventDefault();
    navigate(href);
  };
  window.addEventListener('popstate', onPop);
  document.addEventListener('click', onClick);
  return () => {
    window.removeEventListener('popstate', onPop);
    document.removeEventListener('click', onClick);
  };
}
