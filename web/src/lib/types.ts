// Wire types for worktrail API v1. Hand-written from docs/api-v1.md - keep the two in sync.

export type Kind = 'page' | 'task' | 'block' | 'entry' | 'day';
export type Source = 'manual' | 'claude_code' | 'claude_chat' | 'import';
export type TaskStatus = 'planning' | 'todo' | 'doing' | 'ops' | 'done' | 'cancelled';
/** Progress state of a piece of work (board column). Separate from tags; for a task it always equals `status`. */
export type WorkState = TaskStatus;
export type EntryStatus = 'live' | 'final' | 'trivial';
export type TestStatus = 'passed' | 'failed' | 'unknown';

export interface Facts {
  session_id: string;
  project: string | null;
  git: {
    root_name: string | null;
    branch: string | null;
    start_sha: string | null;
    end_sha: string | null;
    commits: { sha: string; subject: string }[];
  };
  active_spans: [string, string][];
  active_minutes: number;
  prompts: { ts: string; text: string; from?: PromptFrom }[];
  files: { path: string; edits: number; via: 'tool' | 'git' }[];
  commands: { ts: string; cmd: string; desc: string | null; status: 'ok' | 'failed' }[];
  tests: { ts: string; cmd: string; status: TestStatus; summary: string | null }[];
  end_reason: string | null;
  has_narrative: boolean;
}

export interface Item {
  id: string;
  kind: Kind;
  title: string;
  body_md: string;
  parent_id: string | null;
  start_at: string | null;
  end_at: string | null;
  all_day: boolean;
  local_date: string | null;
  status: string | null;
  progress: number | null;
  project: string | null;
  tags: string[];
  props: Record<string, unknown>;
  facts: Facts | null;
  pending_md: string | null;
  source: Source;
  source_ref: string | null;
  locked_fields: string[];
  sort_key: number | null;
  /** Progress state shown on the board; null = not on the board. A task always has one (its status). */
  work_state: WorkState | null;
  /** When work_state last changed. */
  work_state_at: string | null;
  created_at: string;
  updated_at: string;
  deleted_at: string | null;
}

export type LinkRel = 'depends_on' | 'logs' | 'mentions' | 'continues';
export interface Link {
  src: string;
  dst: string;
  rel: LinkRel;
}

/** Fields a client may send on POST /items and PATCH /items/{id}. */
export type ItemInput = Partial<
  Pick<
    Item,
    | 'kind'
    | 'title'
    | 'body_md'
    | 'parent_id'
    | 'start_at'
    | 'end_at'
    | 'all_day'
    | 'local_date'
    | 'status'
    | 'progress'
    | 'project'
    | 'tags'
    | 'props'
    | 'source'
    | 'sort_key'
    | 'work_state'
    // PATCH only: an emptied/shortened list hands fields back to the automatic fold; null dismisses a pending narrative.
    | 'locked_fields'
    | 'pending_md'
  >
>;

export interface ItemDetail {
  item: Item;
  links_out: Link[];
  links_in: Link[];
}

export interface Revision {
  id: number;
  rev_at: string;
  actor: 'user' | 'hook' | 'mcp';
  snapshot: Item;
}

export interface Tag {
  id: number;
  name: string;
  color: string | null;
  count: number;
}

export type CaptureState = 'on' | 'off' | 'pending';

/** One project (the folder the sessions ran in) with its totals. GET /projects, newest activity first. */
export interface ProjectSummary {
  /** '' = the items without a project. */
  name: string;
  /** Items of the project, all kinds. */
  count: number;
  /** Folder path of the project on the machine that recorded it. */
  root: string | null;
  sessions: number;
  entries: number;
  active_minutes: number;
  first_at: string | null;
  last_at: string | null;
  /** Whether the collector records this folder. */
  capture_state: CaptureState | null;
  work_states: Record<WorkState, number>;
  /** Title of the most recent session. */
  last_title: string | null;
  /** Hidden by the owner: the other views leave its items out. */
  hidden?: boolean;
}
/** Name lookups (filters, autocomplete) only need the name. */
export type Project = ProjectSummary;

export interface SessionSummary {
  session_id: string;
  title: string | null;
  summary: string | null;
  first_at: string | null;
  last_at: string | null;
  active_minutes: number;
  /** Journal days the session touched, ascending. */
  days: string[];
  origin: 'live' | 'import' | 'mixed';
  has_narrative: boolean;
  counts: { prompts: number; files: number; commands: number; tests_passed: number; tests_failed: number; commits: number };
  branch: string | null;
  /** One journal entry per day, ascending (trivial ones included). */
  entries: ItemLite[];
}

export interface ProjectDetail {
  project: ProjectSummary;
  /** Newest first. */
  sessions: SessionSummary[];
  /** Everything else filed under the project: tasks, documents, blocks, hand-written entries (not the note). */
  items: ItemLite[];
  top_files: { path: string; edits: number; sessions: number }[];
  note: Item | null;
}

export interface Me {
  username: string;
  tz: string;
  day_boundary_hour: number;
  /** The server's current journal date (owner time zone and day boundary). */
  today: string;
}

export interface JournalDay {
  date: string;
  day: Item | null;
  entries: Item[];
  prev_date: string | null;
  next_date: string | null;
}

/** An open check box in a document: its line (from 0), its nesting and its text (Markdown). */
export interface OpenCheck {
  line: number;
  depth: number;
  text: string;
}
export interface TodoGroup {
  item: ItemLite;
  open: OpenCheck[];
  done: number;
}
export interface TodayData {
  date: string;
  overdue: ItemLite[];
  doing: ItemLite[];
  waiting: { planning: number; todo: number };
  todos: TodoGroup[];
}

export interface JournalDaySummary {
  date: string;
  entry_count: number;
  active_minutes: number;
  projects: string[];
  /** How many of entry_count are trivial sessions. */
  trivial_count: number;
}

export interface TimelineEvent {
  event_id: string;
  item_id: string;
  kind: 'block' | 'entry' | 'task';
  title: string;
  start: string;
  end: string;
  actual: boolean;
  editable: boolean;
  project: string | null;
  tags: string[];
  status: string | null;
  work_state: WorkState | null;
  parent_id: string | null;
}

export interface GanttTask {
  id: string;
  /** Tasks, and items of other kinds that are on the status board. */
  kind: Kind;
  code: string | null;
  title: string;
  parent_id: string | null;
  start_at: string | null;
  end_at: string | null;
  status: string | null;
  progress: number | null;
  project: string | null;
  tags: string[];
  sort_key: number | null;
  work_state: WorkState | null;
  actual_minutes: number;
  entries: {
    id: string;
    title: string;
    start_at: string | null;
    end_at: string | null;
    /** Journal day of the entry, for the link to /journal/:date. */
    local_date: string | null;
    active_minutes: number;
  }[];
}

export interface GanttData {
  tasks: GanttTask[];
  links: Link[];
}

/** GET /items?lite=true and search results: an item without its body and facts. */
export type ItemLite = Omit<Item, 'body_md' | 'facts'>;
export type SearchItem = ItemLite;
export interface SearchResult {
  item: SearchItem;
  snippet: string;
  /** YYYY-MM-DD the result is filed under; results are grouped by this. */
  date: string;
}
export interface SearchResponse {
  results: SearchResult[];
  total: number;
}

/** GET /board: items that have a progress state, grouped by it. */
export interface BoardData {
  columns: Record<WorkState, ItemLite[]>;
  /** Totals per state before the done_days cut. */
  counts: Record<WorkState, number>;
  /** Projects that have at least one item on the board (for the filter). */
  projects: string[];
}

export interface SearchParams {
  q?: string;
  kind?: Kind | '';
  tag?: string;
  project?: string;
  source?: Source | '';
  from?: string;
  to?: string;
  limit?: number;
  offset?: number;
}

export interface ApiErrorBody {
  error: string;
  message?: string;
  current?: Item;
}

/** Who delivered a prompt no person typed in the session (see `lib/delivered.ts`). */
export interface PromptFrom {
  kind: 'handoff' | 'message' | 'report' | 'waiting' | 'task' | string;
  name?: string;
}
