// The one fetch wrapper for /api/v1 plus typed endpoint functions.
import type {
  ApiErrorBody, BoardData, GanttData, Item, ItemDetail, ItemInput, ItemLite, JournalDay, JournalDaySummary, Kind, Link, Me,
  Project, ProjectDetail, Revision, SearchParams, SearchResponse, Tag, TimelineEvent, WorkState, TodayData,
} from './types';
import { tr } from './i18n';

const BASE = '/api/v1';

export class ApiError extends Error {
  status: number;
  code: string;
  /** Present on 409 conflict: the server's current version of the item. */
  current?: Item;
  constructor(status: number, code: string, message: string, current?: Item) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.current = current;
  }
}

/** Korean text for an error shown to the owner. */
export function errorText(e: unknown): string {
  if (e instanceof ApiError) {
    switch (e.code) {
      case 'network': return tr('서버에 연결할 수 없습니다.');
      case 'unauthorized': return tr('로그인이 필요합니다.');
      case 'invalid_credentials': return tr('아이디 또는 비밀번호가 맞지 않습니다.');
      case 'bad_origin': return tr('요청 출처가 서버 주소와 달라 거부되었습니다.');
      case 'not_found': return tr('항목을 찾을 수 없습니다.');
      case 'conflict': return tr('다른 곳에서 먼저 수정되었습니다.');
      case 'cycle': return tr('순환 의존이 생겨 연결할 수 없습니다.');
      case 'validation': return e.message ? tr('입력값이 올바르지 않습니다: {message}', { message: e.message }) : tr('입력값이 올바르지 않습니다.');
      default: return e.message || tr('서버 오류 ({status})', { status: e.status });
    }
  }
  return e instanceof Error ? e.message : String(e);
}

type Query = Record<string, string | number | boolean | null | undefined>;

interface RequestOptions {
  query?: Query;
  body?: unknown;
  /** Sent as If-Match (the item's updated_at). */
  ifMatch?: string | null;
  signal?: AbortSignal;
  /** Do not redirect to /login on 401 (used by the login call and the session probe). */
  noAuthRedirect?: boolean;
}

let onUnauthorized: () => void = () => {};
export function setUnauthorizedHandler(fn: () => void): void {
  onUnauthorized = fn;
}

export function buildQuery(query?: Query): string {
  if (!query) return '';
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v === undefined || v === null || v === '') continue;
    sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
}

export async function request<T>(method: string, path: string, opts: RequestOptions = {}): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  let body: string | undefined;
  if (opts.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(opts.body);
  }
  if (opts.ifMatch) headers['If-Match'] = opts.ifMatch;

  let res: Response;
  try {
    res = await fetch(BASE + path + buildQuery(opts.query), {
      method,
      headers,
      body,
      credentials: 'include',
      signal: opts.signal,
    });
  } catch (e) {
    if (e instanceof DOMException && e.name === 'AbortError') throw e;
    throw new ApiError(0, 'network', tr('서버에 연결할 수 없습니다.'));
  }

  if (res.status === 204) return undefined as T;

  let data: unknown = null;
  const text = await res.text();
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }

  if (!res.ok) {
    const err = (data ?? {}) as Partial<ApiErrorBody>;
    const code = typeof err.error === 'string' ? err.error : `http_${res.status}`;
    if (res.status === 401 && !opts.noAuthRedirect) onUnauthorized();
    throw new ApiError(res.status, code, typeof err.message === 'string' ? err.message : '', err.current);
  }
  return data as T;
}

interface ListQuery {
  kind?: Kind;
  project?: string;
  tag?: string;
  parent_id?: string;
  status?: string;
  /** A progress state, or `any` (has one) / `none` (has none). */
  work_state?: WorkState | 'any' | 'none';
  /** Exact title (the server trims and NFC-normalizes), for resolving a [[Title]] link. */
  title?: string;
  include_deleted?: boolean;
  /** The item's number: CC-12, or a document number. */
  code?: string;
  limit?: number;
  offset?: number;
}

/** Path segment of a project; `~none` stands for the items without one. */
const projectSeg = (name: string) => (name === '' ? '~none' : encodeURIComponent(name));

export interface CustomIcon {
  name: string;
  /** Address of its image on this server. */
  url: string;
}
export interface StoredFile {
  id: string;
  name: string;
  size: number;
  /** Address of the file on this server: /files/<id>/<name>. */
  url: string;
}

/** Store a file on the server. XMLHttpRequest, because fetch cannot report upload progress. */
export function uploadFile(file: File, onProgress?: (fraction: number) => void): Promise<StoredFile> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', `${BASE}/files?name=${encodeURIComponent(file.name)}`);
    xhr.withCredentials = true;
    xhr.responseType = 'json';
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress?.(e.loaded / e.total);
    xhr.onerror = () => reject(new ApiError(0, 'network', tr('서버에 연결할 수 없습니다.')));
    xhr.onload = () => {
      const data = xhr.response as (StoredFile & Partial<ApiErrorBody>) | null;
      if (xhr.status >= 200 && xhr.status < 300 && data?.url) resolve(data);
      else reject(new ApiError(xhr.status, data?.error ?? `http_${xhr.status}`, data?.message ?? ''));
    };
    xhr.setRequestHeader('Content-Type', 'application/octet-stream');
    xhr.send(file);
  });
}

export const api = {
  // auth
  login: (username: string, password: string) =>
    request<{ username: string }>('POST', '/auth/login', { body: { username, password }, noAuthRedirect: true }),
  logout: () => request<void>('POST', '/auth/logout'),
  me: (noAuthRedirect = false) => request<Me>('GET', '/me', { noAuthRedirect }),

  // items
  listItems: (query: ListQuery = {}) => request<{ items: Item[] }>('GET', '/items', { query: { ...query } }).then((r) => r.items),
  /** The list without bodies and facts (server default limit 5000): page tree, task pickers, title lookups. */
  listItemsLite: (query: ListQuery = {}) =>
    request<{ items: ItemLite[] }>('GET', '/items', { query: { ...query, lite: true } }).then((r) => r.items),
  createItem: (input: ItemInput & { kind: Kind }) => request<Item>('POST', '/items', { body: input }),
  getItem: (id: string) => request<ItemDetail>('GET', `/items/${encodeURIComponent(id)}`),
  patchItem: (id: string, patch: ItemInput, ifMatch?: string | null) =>
    request<Item>('PATCH', `/items/${encodeURIComponent(id)}`, { body: patch, ifMatch }),
  deleteItem: (id: string) => request<void>('DELETE', `/items/${encodeURIComponent(id)}`),
  restoreItem: (id: string) => request<Item>('POST', `/items/${encodeURIComponent(id)}/restore`),
  revisions: (id: string) =>
    request<{ revisions: Revision[] }>('GET', `/items/${encodeURIComponent(id)}/revisions`).then((r) => r.revisions),
  restoreRevision: (id: string, revId: number) =>
    request<Item>('POST', `/items/${encodeURIComponent(id)}/revisions/${revId}/restore`),
  mergePending: (id: string) => request<Item>('POST', `/items/${encodeURIComponent(id)}/merge-pending`),

  // links, tags, projects
  putLink: (link: Link) => request<void>('PUT', '/links', { body: link }),
  deleteLink: (link: Link) => request<void>('DELETE', '/links', { query: { ...link } }),
  tags: () => request<{ tags: Tag[] }>('GET', '/tags').then((r) => r.tags),
  patchTag: (id: number, patch: { name?: string; color?: string | null }) =>
    request<Tag>('PATCH', `/tags/${id}`, { body: patch }),
  projects: (signal?: AbortSignal) => request<{ projects: Project[] }>('GET', '/projects', { signal }).then((r) => r.projects),
  project: (name: string, signal?: AbortSignal) => request<ProjectDetail>('GET', `/projects/${projectSeg(name)}`, { signal }),
  /** Creates the project's note or replaces its text; later edits may also go through patchItem. */
  putProjectNote: (name: string, body_md: string) =>
    request<Item>('PUT', `/projects/${projectSeg(name)}/note`, { body: { body_md } }),
  /** Rename a project; naming an existing one merges into it. */
  renameProject: (name: string, to: string) =>
    request<unknown>('POST', `/projects/${projectSeg(name)}/rename`, { body: { to } }),

  /** Hide a project from the journal, board, timetable, Gantt and search, or show it again. */
  /** The owner's own icons (":name" in a document). */
  listIcons: () => request<{ icons: CustomIcon[] }>('GET', '/icons').then((r) => r.icons),
  putIcon: (name: string, fileId: string) =>
    request<{ icon: CustomIcon }>('PUT', `/icons/${encodeURIComponent(name)}`, { body: { file_id: fileId } }).then((r) => r.icon),
  deleteIcon: (name: string) => request<void>('DELETE', `/icons/${encodeURIComponent(name)}`),
  setProjectHidden: (name: string, hidden: boolean) =>
    request<{ project: Project }>('PUT', `/projects/${projectSeg(name)}/hidden`, { body: { hidden } }).then((r) => r.project),

  // views
  journalDay: (date: string, signal?: AbortSignal) =>
    request<JournalDay>('GET', `/journal/${encodeURIComponent(date)}`, { signal }),
  journalRange: (from: string, to: string, signal?: AbortSignal) =>
    request<{ days: JournalDaySummary[] }>('GET', '/journal', { query: { from, to }, signal }).then((r) => r.days),
  timeline: (from: string, to: string, signal?: AbortSignal) =>
    request<{ events: TimelineEvent[] }>('GET', '/timeline', { query: { from, to }, signal }).then((r) => r.events),
  /** done_days cuts the done/cancelled columns to the last N days (0 = everything). */
  board: (query: { project?: string; tag?: string; kind?: Kind | ''; done_days?: number } = {}, signal?: AbortSignal) =>
    request<BoardData>('GET', '/board', { query: { ...query }, signal }),
  today: () => request<TodayData>('GET', '/today'),
  /** Tick or untick one check box of a document; a conflict when it is not there any more. */
  checkItem: (id: string, box: { line: number; text: string; checked: boolean }) =>
    request<Item>('POST', `/items/${encodeURIComponent(id)}/check`, { body: box }),
  gantt: (project?: string) => request<GanttData>('GET', '/gantt', { query: { project } }),
  search: (params: SearchParams, signal?: AbortSignal) =>
    request<SearchResponse>('GET', '/search', { query: { ...params }, signal }),
};
