# worktrail API v1 — contract between server, web UI and hook client

This file is the single source of truth for the wire format. The server implements it, the web UI and `worktrail-hook` consume it. If an implementer finds the contract wrong or insufficient, they change THIS FILE first (append to "Changelog" at the bottom) and then the code.

All bodies are JSON (`Content-Type: application/json`), UTF-8. Timestamps are RFC 3339 UTC strings. The server accepts any RFC 3339 timestamp (any offset, any precision) and always emits millisecond precision, the same form as JavaScript's `toISOString()`: `2026-12-09T01:40:00.000Z`. Parse timestamps before comparing them with values produced elsewhere. Dates are `YYYY-MM-DD` in the owner's time zone. IDs are ULID strings. Text (titles, bodies, tags, projects, search queries) is NFC-normalized by the server.

## Server configuration (environment variables)

| Variable | Default | Meaning |
|---|---|---|
| `WORKTRAIL_BIND` | `0.0.0.0:8787` | listen address (dev phase: all interfaces, no IP restriction) |
| `WORKTRAIL_DATA_DIR` | `./data` | holds `workspace.db` (plus its `-wal`/`-shm` files); `files/` (attachments), `backups/`; `attachments/`, `export/` are reserved for later versions |
| `WORKTRAIL_COOKIE_SECURE` | `false` | set `true` once served over HTTPS |
| `WORKTRAIL_TZ` | `Asia/Seoul` | owner time zone for `local_date` |
| `WORKTRAIL_DAY_BOUNDARY_HOUR` | `4` | hour at which a new journal day starts |
| `WORKTRAIL_WEB_DIR` | unset | if set, serve the SPA from this directory instead of the embedded build |
| `WORKTRAIL_BACKUP_DIR` | `<data dir>/backups` | where backups are written |
| `WORKTRAIL_BACKUP_KEEP` | `14` | how many daily backups are kept; `0` turns daily backups off |

CLI: `worktrail serve`, `worktrail set-password [--username U]` (password from `WORKTRAIL_PASSWORD` env or prompt), `worktrail token new --name N` (prints the token once), `worktrail backup` (one backup now, as `manual-<time>`), `worktrail seed-demo` (inserts clearly marked sample data, tag `샘플`), `worktrail clear-demo`, `worktrail reindex`, `worktrail refold`, `worktrail capture list | policy <all|approved_only> | set <project> <on|off> | forget <project>` (see "Capture policy").

Sample data: `seed-demo` stamps the rows it creates in an internal column that is not part of `Item` and cannot be read or set through the API. `clear-demo` (and the clearing `seed-demo` does first) goes by that stamp only: an item of the owner's is never removed, whatever its tags. The tag `샘플` is an ordinary tag put on the sample rows for the owner to see and filter by. A sample row the owner edited after seeding is not erased: it goes to the trash, loses the stamp and is an ordinary item from then on (restorable with its revisions). An owner item filed under a sample page or task moves to the top level (`parent_id: null`) when the sample is cleared.

`reindex` rebuilds the search index, applies the current redaction rules to the stored session events and to the snapshots of automatic (`hook`) revisions, re-folds every session and recomputes the derived columns. Text the owner wrote is not touched by it.

`refold` does the re-fold alone: every stored session is folded again from its events, so a change of the fold (for example the title rule) reaches entries that are already stored, without importing or capturing anything again. Like every fold it leaves `locked_fields` (a title the owner set by hand) and `work_state` alone. It prints how many entries changed and how many got another title. Run it with the server stopped or running; it is one transaction.

Files: on Unix the server creates the data directory with mode `0700` and keeps the database files (`workspace.db`, `-wal`, `-shm`) at `0600`. An existing data directory that other users can enter is left as it is and reported once at start on stderr.

## Auth

- Browser: cookie session. `POST /api/v1/auth/login` sets the cookie `worktrail_session` (HttpOnly, SameSite=Lax, Path=/, Max-Age 90 days, `Secure` per config). Setting a new password signs out every browser session.
- Machines: `Authorization: Bearer <token>`.
- Every `/api/v1/*` route except `auth/login` returns `401 {"error":"unauthorized"}` without a valid session or token.
- Mutating requests made with a cookie must carry an `Origin` (or `Referer`) whose host (with port) matches the request `Host` or `X-Forwarded-Host`, else `403 {"error":"bad_origin"}`. Bearer requests are exempt. `auth/login` is refused the same way when it carries a foreign `Origin` (a login without `Origin`, e.g. from curl, is allowed). A dev proxy must therefore keep the browser's `Host` (Vite: `changeOrigin: false`) or send `X-Forwarded-Host`.

| Method | Path | Body | Success |
|---|---|---|---|
| POST | `/api/v1/auth/login` | `{username, password}` | `200 {username}` + cookie; `401 {"error":"invalid_credentials"}` |
| POST | `/api/v1/auth/logout` | – | `204` |
| GET | `/api/v1/me` | – | `200 {username, tz, day_boundary_hour, today}` (`today` = current journal date `YYYY-MM-DD`, computed with `tz` and the day boundary) |

## Errors

`{"error": "<code>", "message": "<human text>"}` with a fitting status: `400 bad_request`, `401 unauthorized` (`401 invalid_credentials` on login), `403 bad_origin`, `404 not_found`, `409 conflict` / `409 cycle`, `413 too_large` (transcript import), `422 validation`, `500 internal`. `message` is Korean text meant for the owner. `400` is used for an unreadable body or query parameter, `422` for a readable body with an invalid value. A `409 conflict` carries `"current": Item` when the server knows the item that is in the way.

`GET` responses under `/api/v1` carry a weak `ETag` and `Cache-Control: private, no-cache`; a request with a matching `If-None-Match` gets `304`. Responses are compressed (gzip or brotli) when the client asks for it.

## Item

```ts
type Kind = 'page' | 'task' | 'block' | 'entry' | 'day';
type Source = 'manual' | 'claude_code' | 'claude_chat' | 'import';

interface Item {
  id: string;
  kind: Kind;
  title: string;
  body_md: string;
  parent_id: string | null;
  start_at: string | null;
  end_at: string | null;
  all_day: boolean;
  local_date: string | null;      // journal day; server computes it from start_at when omitted
  status: string | null;          // task: 'todo'|'doing'|'done'|'cancelled'; entry: 'live'|'final'|'trivial'
  progress: number | null;        // task 0..100
  project: string | null;
  tags: string[];                 // tag names
  props: Record<string, unknown>;
  facts: Facts | null;            // only session entries
  pending_md: string | null;      // narrative that arrived after the owner edited body_md
  source: Source;
  source_ref: string | null;
  locked_fields: string[];        // fields the owner edited by hand on an auto entry:
                                  // subset of title, body_md, start_at, end_at, project, tags, status, local_date
  sort_key: number | null;
  work_state: 'todo' | 'doing' | 'done' | 'cancelled' | null;   // progress state for the status board; null = not on the board
  work_state_at: string | null;   // when work_state last changed (null while work_state is null)
  created_at: string;
  updated_at: string;
  deleted_at: string | null;
}

interface Facts {
  session_id: string;
  project: string | null;
  git: { root_name: string | null; branch: string | null; start_sha: string | null; end_sha: string | null;
         commits: { sha: string; subject: string }[] };
  active_spans: [string, string][];   // [start, end] UTC; a gap of 5+ minutes starts a new span
  active_minutes: number;
  prompts: { ts: string; text: string; from?: { kind: string; name?: string } }[];
  files: { path: string; edits: number; via: 'tool' | 'git' }[];
  commands: { ts: string; cmd: string; desc: string | null; status: 'ok' | 'failed' }[];
  tests: { ts: string; cmd: string; status: 'passed' | 'failed' | 'unknown'; summary: string | null }[];
  end_reason: string | null;
  has_narrative: boolean;
  origin?: 'live' | 'import' | 'mixed';  // where the facts came from; missing = 'live'. 'import'/'mixed': show as imported ("가져옴")
}

interface Link { src: string; dst: string; rel: 'depends_on' | 'logs' | 'mentions' | 'continues'; }
```

Link direction: `depends_on` src = task, dst = its predecessor. `logs` src = entry, dst = task. `mentions` src = page, dst = mentioned item. `continues` src = later entry, dst = earlier entry of the same session.

## Items

| Method | Path | Notes |
|---|---|---|
| GET | `/api/v1/items?kind=&project=&tag=&parent_id=&status=&work_state=&title=&include_deleted=false&lite=false&limit=&offset=` | `200 {items: Item[]}`. `work_state=` is one of `todo`, `doing`, `done`, `cancelled`, `any` (has a state) or `none` (has none); another value is `400`. `parent_id=root` means top-level. `title=` is an exact match (after trimming and NFC), for resolving a `[[Title]]` link to an id. Ordered by `sort_key` (items without one last), then `created_at`. `limit` defaults to 500 (max 5000). `lite=true` returns the items without `body_md` and `facts` (type `ItemLite`, the same shape as search results) and defaults `limit` to the maximum 5000: use it for the page tree, task pickers and title lookups. |
| POST | `/api/v1/items` | body: any subset of Item fields except id/source_ref/facts/locked_fields/timestamps (those are ignored when sent); `kind` required. `201 Item`. Defaults: a task gets `status: 'todo'`, `progress: 0`; `local_date` is computed from `start_at`, or is today for an `entry`/`day` without `start_at`. `source` may be sent as `manual` (the default), `claude_chat` or `import`; `claude_code` is refused with `422` (session entries are only made by the ingest). See "Day notes" below for `kind: 'day'`. |
| GET | `/api/v1/items/{id}` | `200 {item: Item, links_out: Link[], links_in: Link[]}`. Also returns an item that is in the trash (`deleted_at` set). |
| PATCH | `/api/v1/items/{id}` | partial Item. `If-Match: <updated_at>` is optional (see "PATCH rules"); mismatch gives `409 {"error":"conflict","current": Item}`. Writes a revision first. When an edit changes `title`, `body_md`, `start_at`, `end_at`, `project`, `tags`, `status` or `local_date` of an item whose `source` is `claude_code`, the server adds that field name to `locked_fields`. `200 Item`. See "PATCH rules" below. |
| DELETE | `/api/v1/items/{id}` | soft delete, `204` (also when the item is already in the trash). An item with children can be deleted: every descendant in the `parent_id` tree (sub-pages, sub-tasks, blocks attached to a task) goes to the trash with it, with the same `deleted_at`. Links stay stored and reappear on restore. |
| POST | `/api/v1/items/{id}/restore` | undelete, together with the descendants that were deleted with it (descendants deleted earlier on their own stay in the trash). When the item's own parent is still in the trash (or no longer exists), the restored item moves to the top level: the returned Item has `parent_id: null`. `200 Item`. `409 conflict` when it is a day note and its date has a new note meanwhile. |
| GET | `/api/v1/items/{id}/revisions` | `200 {revisions: {id: number, rev_at: string, actor: 'user'|'hook'|'mcp', snapshot: Item}[]}` newest first (at most 200). `snapshot` is the item as it was BEFORE the change; `rev_at` and `actor` say when and by whom it was changed. |
| POST | `/api/v1/items/{id}/revisions/{rev_id}/restore` | sets the editable fields back to the snapshot (this is itself an edit and writes a revision). `200 Item` |
| POST | `/api/v1/items/{id}/merge-pending` | append `pending_md` to `body_md` under a `---` separator, clear it. `200 Item` (unchanged item when there is nothing pending) |

The POST endpoints `restore`, `revisions/.../restore` and `merge-pending` take no body.

Day notes: the free note of a journal day is an item of `kind: 'day'`. The client reads it from `GET /journal/{date}` (`day`, or `null`). To write the first text it sends `POST /items {kind: 'day', local_date: 'YYYY-MM-DD', body_md}` (`local_date` defaults to today); afterwards it PATCHes that item. There is at most one day note per `local_date`: a second POST gives `409 conflict` with the existing note in `current`, which the client should then PATCH instead. A deleted day note frees its date.

```ts
type ItemLite = Omit<Item, 'body_md' | 'facts'>;   // GET /items?lite=true and search results
```

PATCH rules:

- Only fields whose value actually differs count as changed. A PATCH that changes nothing returns the item as is: no revision, `updated_at` unchanged. A client may therefore send a whole Item back; read-only fields (`id`, `facts`, `source`, `source_ref`, timestamps) are ignored. `kind` cannot change (`422`).
- `If-Match` is optional. Without it (or with `If-Match: *`) the PATCH always applies: last write wins, and the previous state is still in the revisions. With it the server compares the value (quotes and a `W/` prefix are tolerated) with the item's current `updated_at`. Send it for edits of long text (`body_md`, `title`), where overwriting someone else's change loses work; single-property changes (tags, dates from a drag, `parent_id`, `sort_key`, status) may go without.
- `updated_at` is strictly increasing per item, so `If-Match` always detects an intervening write.
- `If-Match` on a session entry (`source: 'claude_code'`): the hook bumps `updated_at` whenever a new fact arrives, which for a running session is after nearly every turn. A PATCH whose `If-Match` is older than `updated_at` is therefore still applied when both hold: (1) every field it changes is already in `locked_fields` (the fold never writes those), and (2) nothing but the hook wrote to the item since the `If-Match` stamp (no edit through `/items` in between). The response is the current Item with the edit applied, so the client picks up the new facts. Otherwise it is `409` as usual: a first edit of an unlocked field with a stale stamp, a change of `locked_fields` itself, or an owner edit from another window. Manual items keep the strict rule.
- Every edit through `/items` counts as the owner's edit (`actor: 'user'`) and locks fields, whether it was authenticated by cookie or by bearer token. Only the ingest endpoint acts as `hook`. The document tools of the MCP endpoint act as `mcp`: they change pages only (a new title is followed by the links of other items, as after every rename) and lock nothing.
- `locked_fields` may be sent in a PATCH (subset of `title`, `body_md`, `start_at`, `end_at`, `project`, `tags`, `status`, `local_date`) to unlock a field and hand it back to the automatic fold. The hand-back happens in the same request: the server re-folds the session and the returned Item already carries the fold's value for the unlocked field. Unlocking `body_md` also clears `pending_md` (the body is the automatic one again, so nothing is waiting to be merged); the owner's text stays in the revisions.
- `status` and `local_date` of a session entry are the owner's once changed: setting an entry to `trivial` (hide), `final` or `live`, or moving it to another journal day, locks the field, and later events of that session no longer change it. `source_ref` keeps the fold's date, so the entry is still the same entry.
- `pending_md: null` dismisses a pending narrative without merging it.
- `work_state` (see "Status board"): for a `task` it is the same thing as `status`. Sending either field in a POST or PATCH sets both; sending both with different values is `422` (also `status: null` next to a `work_state`). For every other kind it is a field of its own: `null` by default, one of the four states or `null` (clears it) in a POST or PATCH, any other value `422`; `status` of an entry keeps meaning `live`/`final`/`trivial`. `work_state_at` is set by the server to the item's new `updated_at` whenever the state changes, and to `null` when the state is cleared; it cannot be sent. A change of `work_state` writes a revision like any other edit and is brought back by restoring a revision. It is not a locked field and never adds to `locked_fields`: the session fold neither reads nor writes `work_state`, `work_state_at` or `sort_key`, so ingest, transcript import, `reindex` and `refold` leave them as they are. For the same reason a PATCH that changes only `work_state` and/or `sort_key` of a session entry is applied even with an `If-Match` that newer facts of the hook have overtaken (no `If-Match` is needed at all to move a card).
- When `start_at` changes and `local_date` is not part of the PATCH, the server recomputes `local_date` (not for `day` items and not for `claude_code` entries, whose day is fixed by `source_ref`).
- `parent_id` must name an existing item (`422`) and must not create a loop (`409 cycle`).
- `status` is validated for tasks and entries (`422`); `progress` must be 0..100; `end_at` must not be before `start_at`.
- When `body_md` is saved, `[[Title]]`, `[[Title|label]]` and `[[<item id>]]` references are resolved (exact title, pages first) and stored as `mentions` links from this item; references that match nothing are skipped until the next save.

## Links, tags, projects

| Method | Path | Notes |
|---|---|---|
| PUT | `/api/v1/links` | body `Link`. `204` (also when the link already exists). A `depends_on` link that would create a cycle gives `409 {"error":"cycle"}`. `404` when `src` or `dst` does not exist; `422` when the kinds do not fit (`depends_on`: task → task, `logs`: entry → task). There is one dependency type: finish-to-start (the predecessor `dst` ends before `src` starts). A Gantt widget that can draw other types must offer only this one. |
| DELETE | `/api/v1/links?src=&dst=&rel=` | `204` |
| GET | `/api/v1/tags` | `200 {tags: {id: number, name: string, color: string|null, count: number}[]}` ordered by name; `count` ignores items in the trash |
| PATCH | `/api/v1/tags/{id}` | `{name?, color?}`. Renaming to an existing name merges the two tags. `200` tag (after a merge: the surviving tag, which has a different `id` than the one in the URL). A merge writes one revision (`actor: 'user'`) on every item that carried the tag merged away; its snapshot holds the tags as they were, so the merge can be traced and undone per item. A plain rename writes none. A renamed or merged tag does not come back on session entries (see Ingest). |
| GET | `/api/v1/projects` | `200 {projects: ProjectSummary[]}` (see "Projects"; each row still carries `name` and `count`) |

## Views

### Journal

`GET /api/v1/journal/{date}` →

```ts
{ date: string; day: Item | null; entries: Item[];      // kind 'entry', ordered by start_at; status 'trivial' included, UI hides by default
  prev_date: string | null; next_date: string | null }  // nearest days that have entries
```

`{date}` may be the literal `today` (the server's current journal date, also available as `me.today`).

`GET /api/v1/journal?from=YYYY-MM-DD&to=YYYY-MM-DD` → `{days: {date: string, entry_count: number, active_minutes: number, projects: string[], trivial_count: number}[]}` (only days with entries; `entry_count` includes the `trivial_count` trivial ones; `to` defaults to today and `from` to 30 days before `to`). `active_minutes` of a hand-written entry is `end_at - start_at`.

### Timetable

`GET /api/v1/timeline?from=<RFC3339>&to=<RFC3339>` →

```ts
{ events: { event_id: string;        // unique per drawn box: item id, or `${item_id}#${span_index}` for entry spans
            item_id: string; kind: 'block' | 'entry' | 'task';
            title: string; start: string; end: string;
            actual: boolean;         // true for session entry spans
            editable: boolean;       // false for entry spans (edit the entry instead)
            project: string | null; tags: string[]; status: string | null;
            work_state: 'todo' | 'doing' | 'done' | 'cancelled' | null; parent_id: string | null }[] }
```

Blocks: one event each. Entries: one event per `facts.active_spans` element, or one event for `start_at..end_at` when there are no facts. Tasks are not included here (they live in the Gantt); only blocks and entries overlapping the window are returned, ordered by `start`. An item with a start but no end is drawn 15 minutes long. Items without `start_at` are never returned. (Implementation bound: an item that starts more than 31 days before `from` is not considered.)

### Gantt

`GET /api/v1/gantt?project=` →

```ts
{ tasks: { id: string; kind: Kind; code: string | null; title: string; parent_id: string | null; start_at: string | null; end_at: string | null;
           status: string | null; progress: number | null; project: string | null; tags: string[]; sort_key: number | null;
           work_state: 'todo' | 'doing' | 'done' | 'cancelled' | null;   // equals status
           actual_minutes: number;                      // sum of active_minutes of entries linked with rel 'logs'
           entries: { id: string; title: string; start_at: string | null; end_at: string | null;
                      local_date: string | null;        // journal day of the entry, for a link to /journal/:date
                      active_minutes: number }[] }[];
  links: Link[] }                                        // only rel 'depends_on' between returned tasks
```

`tasks` holds every task and, since 2026-12-11, every item of another kind that is on the status board (`work_state` set): documents and journal entries appear in the chart with their own `start_at`/`end_at`. `entries`, `actual_minutes` and `links` exist for tasks only.

### Today

`GET /api/v1/today` →

```ts
{ date: string;                                          // the current journal date
  overdue: ItemLite[];                                   // pages and tasks in `planning`, `todo` or `doing` whose `end_at` is past, oldest first
  doing: ItemLite[];                                     // the other items in `doing`: those with the nearest end first, journal entries last
  waiting: { planning: number; todo: number };           // how many more are in these states
  todos: { item: ItemLite;                               // pages, tasks and day notes with open check boxes; none that is `done` or `cancelled`
           open: { line: number; depth: number; text: string }[];   // `line` is zero-based; `depth` counts the open boxes above it; `text` is Markdown
           done: number }[] }                            // how many boxes are ticked already
```

`POST /api/v1/items/{id}/check` with `{line, text, checked}` ticks or unticks one box → `200 Item`. It is an ordinary edit (it writes a revision). When `line` no longer holds a box with that `text`, the only box with that text is taken; if there is none, or more than one, `409 conflict` with the current item.

### Status board

`GET /api/v1/board?project=&tag=&kind=&done_days=30` →

```ts
{ columns: { todo: ItemLite[]; doing: ItemLite[]; done: ItemLite[]; cancelled: ItemLite[] };
  counts:  { todo: number; doing: number; done: number; cancelled: number };
  projects: string[] }
```

Every item that has a `work_state` and is not in the trash, of any kind (tasks, journal entries, pages, blocks, day notes), grouped by state. `project`, `tag` and `kind` narrow the board (`kind` other than an item kind is `400`). Inside a column: `sort_key` ascending, items without one last, then `work_state_at` descending (most recently moved first). `done` and `cancelled` list only items whose `work_state_at` lies within the last `done_days` days (default 30; `0` = all; not a non-negative integer → `400`); `counts` are the totals of each state under the same filters before that cut. `projects` lists the distinct projects of all items on the board, in name order, regardless of the filters and of `done_days` (it feeds the project filter, which must not shrink to the selected project).

Moving a card is `PATCH /api/v1/items/{id}` with `{work_state, sort_key?}`. Putting an item on the board is the same PATCH on an item whose `work_state` is `null`; `{work_state: null}` takes it off (not possible for a task with a status: its state is its status).

### Projects

A project is a name: the `project` of items, which for session entries is the folder name of the project root.

```ts
interface ProjectSummary {
  name: string;                  // '' = the items without a project (listed only when there are any; day notes do not count)
  count: number;                 // items of the project that are not in the trash (all kinds)
  root: string | null;           // folder of the project's latest recorded session, else the folder the capture list knows
  sessions: number;              // distinct Claude Code sessions with an entry in the project
  entries: number;               // journal entries (session entries and hand-written ones)
  active_minutes: number;        // sum over those entries
  first_at: string | null;       // start of the earliest entry / end of the latest one; for a project without
  last_at: string | null;        //   entries: created_at of its oldest item / updated_at of its newest
  capture_state: 'on' | 'off' | 'pending' | null;   // the capture list's switch; null = never decided or seen there
  work_states: { todo: number; doing: number; done: number; cancelled: number };   // items by work_state
  last_title: string | null;     // title of the latest entry (a hidden `trivial` one only when there is no other)
}

interface SessionSummary {
  session_id: string;
  title: string | null;          // the session's name (`session_title`), else the title of its latest written-up day, else of its first day
  summary: string | null;        // the narrative summary (whole `## 요약` text) of the latest day that has one, else the session's first meaningful prompt
  first_at: string | null; last_at: string | null;
  active_minutes: number;
  days: string[];                // journal days, ascending
  origin: 'live' | 'import' | 'mixed';
  has_narrative: boolean;
  counts: { prompts: number; files: number;   // files: distinct paths
            commands: number; tests_passed: number; tests_failed: number; commits: number };
  branch: string | null;         // the latest one seen
  entries: ItemLite[];           // the session's entries in this project, one per day, ascending; `trivial` ones included
}
```

| Method | Path | Notes |
|---|---|---|
| GET | `/api/v1/projects` | `200 {projects: ProjectSummary[]}`, ordered by `last_at` descending (projects without one last), then by name. Also lists a project that only has tasks or pages, and a project the capture list knows (`off`, `pending`) that has no item yet (all numbers 0). |
| GET | `/api/v1/projects/{name}` | `200 {project: ProjectSummary, sessions: SessionSummary[], items: ItemLite[], top_files: {path: string, edits: number, sessions: number}[], note: Item \| null}`. `{name}` is percent-encoded; the segment `~none` stands for the items without a project. `sessions`: ordered by `last_at` descending. `items`: everything else of the project that is not in the trash, i.e. tasks, pages, blocks and hand-written journal entries, without the note, in list order (`sort_key`, then `created_at`). `top_files`: the 30 most edited files over the project's sessions (`edits` summed, `sessions` = in how many sessions), by `edits`, then `sessions`, then path. `404` when nothing carries the name. Session entries in the trash are left out everywhere. |
| PUT | `/api/v1/projects/{name}/note` | body `{body_md: string}`. Creates the project's note or replaces its text; `200 Item`. The note is an ordinary item: `kind: 'page'`, `project: <name>`, `source: 'manual'`, `source_ref: 'project-note:<name>'`, title `<name> 프로젝트 메모` (the owner may retitle it). After the first write the UI edits it with the normal `PATCH /items/{id}`; revisions, search, tags and `[[wiki links]]` work as for any page, and it appears in the page list and tree like any top-level page. A note that was moved to the trash is restored by the next `PUT`. One note per project (`source_ref` cannot be set through `/items`). |
| POST | `/api/v1/projects/{name}/rename` | body `{to: string}`. `200 {project: ProjectSummary /* of the new name */, moved: number /* items whose project changed */, merged: boolean /* the new name existed already */}`. `404` when nothing carries `{name}`; `422` for an empty or unusable `to`; `to` equal to the name changes nothing. |
| PUT | `/api/v1/projects/{name}/hidden` | body `{hidden: boolean}`. `200 {project: ProjectSummary}` (`ProjectSummary.hidden: boolean`). Items of a hidden project are left out of `GET /journal`, `/journal/{date}`, `/timeline`, `/gantt`, `/board` and `/search` unless that project is asked for by name (`project=`); `GET /projects` still lists it, `GET /projects/{name}` and `GET /items` still answer. Recording goes on (that is the capture policy). A renamed project stays hidden; merged into another, the target's choice stands. `422` for `~none`, `404` when nothing carries `{name}`. Migration 0008. |
| POST | `/api/v1/files?name=<file name>` | The request body is the file (any content type; at most `WORKTRAIL_MAX_UPLOAD_MB`, default 2048). `201 {id, name, size, url: "/files/<id>/<name>", previewable: boolean}`. `422` for an empty body, `413` when too large. Stored under `<data dir>/files/<id>`. |
| GET | `/files/{id}/{name}` | The stored file (login cookie or token required; `Range` supported; `?download=1` always saves). Images, video, audio, PDF and plain text are served inline, everything else as a download (`application/octet-stream`). |
| GET | `/files/{id}/preview` | PDF made from an office document (doc/docx/ppt/pptx/xls/xlsx/hwp/hwpx/odt/odp/ods/rtf) with LibreOffice (`WORKTRAIL_SOFFICE`, or `soffice`/`libreoffice` on the PATH); made once and kept. `501 {error: "preview_unavailable", message}` when it cannot be made. |

Renaming moves every item of the project (the trash included) to the new name, each with a `user` revision; the capture list row follows (when both names have one, the decision about the new name stands and the old row goes); recorded sessions are re-pointed; the project note becomes the note of the new name unless that one has a note already (then it stays as a plain page of the project). The old name is kept as an alias: a session that reports the old folder name afterwards (the hook route, the events route, a transcript import, `reindex`/`refold`) is recorded and folded under the new name, and the capture switch of the new name decides about it. Aliases follow later renames (`a → b`, then `b → c`: both land on `c`); renaming a project back onto a name that is an alias makes that name a project again. A merge cannot be undone as such: afterwards nothing says which item came from which name, except the revisions. An item the owner gives the old name by hand later is left alone (and makes that name a project again). A session entry whose `project` the owner had locked is moved like every other item; its lock stays.

### Search

`GET /api/v1/search?q=&kind=&tag=&project=&source=&from=YYYY-MM-DD&to=YYYY-MM-DD&limit=50&offset=0` →

```ts
{ results: { item: ItemLite;
             snippet: string;      // plain text with matches wrapped in \u0001 ... \u0002 markers
             date: string }[];     // YYYY-MM-DD the result is filed under (group by this)
  total: number }
```

The snippet uses control characters U+0001 / U+0002 as highlight start/end so the UI can escape the text safely and then turn the markers into `<mark>`. It is about 160 characters around the first match in `body_md` (or in the indexed extras such as file paths), with `…` where text was cut; without a visible match it is the beginning of the body. `limit` is capped at 200. Items in the trash are never found.

`date` is the item's `local_date`, or for items without one (pages, undated tasks) the journal day of `updated_at` (owner time zone and day boundary). `from`/`to` (inclusive) filter on exactly this date, so a result is never shown under a day outside the requested range.

Besides title and body, the index covers the item's tag names and project and, for session entries, branch, edited file paths, commit subjects and test commands.

Inline filters: the words `tag:x`, `project:x`, `kind:x`, `source:x` inside `q` are taken out of the text and used as filters when the corresponding URL parameter is absent.

Query rules (server): NFC-normalize; try the whole `q` as one quoted FTS5 phrase first; if that yields nothing, split on whitespace, terms of 3+ characters go to trigram MATCH (each quoted, embedded quotes doubled), terms of 1–2 characters become `LIKE '%term%'` filters; if all terms are short, run the filtered LIKE scan ordered by recency. An empty `q` with filters lists by recency.

## Ingest (hook client → server)

`POST /api/v1/ingest/claude-code/sessions/{session_id}/events` with a Bearer token.

```ts
// request
{ client_version: string;
  events: { id: string;      // ULID generated by the client, unique per event; server ignores duplicates
            ts: string;      // client clock, UTC
            kind: EventKind;
            payload: object }[] }
// response 200
{ accepted: number; duplicates: number; entry_ids: string[] }
```

Event kinds and payloads (all strings already redacted and truncated by the client; the server redacts again):

| kind | payload |
|---|---|
| `session_start` | `{source: string, project: string, git_root_name: string|null, branch: string|null, head_sha: string|null, model: string|null}` |
| `prompt` | `{text: string, from?: {kind: string, name?: string}}`: `from` is set when no person typed the prompt (see "Delivered prompts" below); `text` is then what the message says, without its wrapping |
| `file_edit` | `{tool: string, path: string, agent: boolean}` (path relative to git root) |
| `bash` | `{command: string, description: string|null, test: {status: 'passed'|'failed'|'unknown', summary: string|null} | null, branch?: string, commits?: {sha: string, subject: string}[]}` (`branch`/`commits`: read from `git commit` output by the server-side mapping) |
| `bash_failed` | `{command: string, exit_code: number|null, error_first_line: string|null, is_test: boolean}` |
| `compact` | `{}` or `{trigger: string|null}` |
| `stop` | `{last_assistant_message: string|null, git_status: {path: string, status: string}[], commits: {sha: string, subject: string}[], head_sha: string|null}` |
| `session_end` | `{reason: string|null}` |
| `narrative` | `{summary: string, done: string[], decisions: {choice: string, reason: string}[], tests_note: string|null, remaining: string[], tags: string[]}` |
| `topic` | `{kind: 'recap'|'plan'|'chapter', text: string, scope?: string}`: a line Claude wrote for the person about the work, from a tool of the Claude desktop app: the summary that closes a turn (`mcp__ccd_turn__wrap_up` `recap`), the sentence that opens a task's plan (`mcp__ccd_turn__update_plan` `intro`, with its `scope`), a chapter name (`mcp__ccd_session__mark_chapter` `title`). Sent by the plugin's PostToolUse hook and read by the transcript import (see "Added 2026-12-15: titles from Claude's own summary") |
| `session_title` | `{title: string}`: the name of the session (the title Claude Code shows for it). Not activity: it opens no journal day, is in no active span and does not resume an ended session, whatever its `ts`. Several: the last one by `(ts, id)` with a non-empty title wins. Written by the transcript import (one per session, replaced when the session is renamed); a client may send it too |

Server behaviour: store events in `session_event` (`INSERT OR IGNORE` on event id), then re-fold ALL events of that session into one entry per `(session_id, local_date)` and upsert on `(source='claude_code', source_ref='<session_id>#<local_date>')`, never touching fields in `locked_fields`. If `body_md` is locked and the freshly rendered narrative differs from what was last rendered, put the new narrative into `pending_md`. Unknown event kinds and missing payload fields must be tolerated.

Details the client can rely on:

- `accepted` counts newly stored events, `duplicates` those whose id was already stored. An event without `id` or without `kind` is skipped and counted in neither; so is an element of `events` that is not an object, and an `id` or `kind` that is not a string (`null`, a number). An event with an unreadable `ts` (also `null` or a number) is stored with the server's receive time. One malformed event never fails the batch; only a body that is not a batch object at all is refused. `entry_ids` lists the session's entries in date order (also when the whole batch was duplicates), leaving out entries that are in the trash. At most 5000 events per request; `session_id` must not contain `#`.
- A client must treat a batch as delivered only when the status is `200` AND the body is this object (`accepted` and `duplicates` numbers, `entry_ids` array). The bundled hook client does so: any other `200` (a proxy page, another service) leaves its cursor in place.
- Unknown kinds are stored (so a later server version can use them) but do not shape the entry.
- A client can check its server address and token with `GET /api/v1/me` and the same `Authorization: Bearer` header (`200` with the account, `401` for a bad token). The request body may be up to 8 MB. `{session_id}` must be percent-encoded in the path.
- Activity: every known kind except `session_end` and `session_title` counts as activity at its `ts`. A journal day gets an entry only if it has activity. Active spans are at least one minute long, but a span never runs past the start of the next span, also not past the first event of the session's next journal day (the spans of two entries of one session do not overlap). `start_at`/`end_at` of the entry are the start of the first and the end of the last span.
- `status`: `trivial` by the trivial rule; otherwise `final` once a `session_end` was seen and nothing happened after it (or for the earlier days of a multi-day session), else `live`. A session that never sends `session_end` stays `live`. A session that ended and is resumed under the same session id is `live` again from its next event, and `facts.end_reason` is cleared until it ends again. Once the owner set `status` by hand it is locked and none of this changes it.
- Several `narrative` events on one day: the last one wins for `summary`, `tests_note` and `remaining`; `done`, `decisions` and `tags` are unioned in order (exact duplicates dropped). So a later `journal_note` should restate the summary and the remaining work and only needs to add new done items and decisions.
- Tags from narratives are only ever added to the entry, and each tag is added once: the server remembers which tags the fold already put on an entry. A tag the owner then renames, merges into another tag or removes from the entry is not added again by the next event of that session or by `reindex`. Tags the owner put on the entry stay (and editing the entry's tags locks them).
- `facts.files` lists edited files first-seen order (`via: 'tool'`, `edits` = number of edit events) plus paths that only appeared in a `stop.git_status` (`via: 'git'`, `edits: 0`). `facts.commands[].desc` of a failed command is `exit <code>: <error_first_line>`. A `bash_failed` with `is_test: true` also becomes a `tests` row with status `failed`.
- The `## 테스트` section holds the narrative's `tests_note` followed by the latest result of each distinct test command.
- A session whose events fall on two journal days produces two entries; the later one gets a `continues` link to the earlier one.
- The hook actor writes a revision only when title or body change, at most one per item per 30 minutes (auto content can always be re-folded from the stored events).

Entry body rendered by the fold (Korean headings, in this order; sections with no content are omitted):

```
## 요약
## 한 일
## 최종 선택과 이유
## 테스트
## 남은 일
```

Without a `narrative` event, `## 요약` holds the last assistant message (truncated) and `facts.has_narrative` is false. Entry title, the first of these that exists; at most 80 characters including the `…` that marks a cut:

1. the first line of the narrative `summary`;
2. the session's name (`session_title`). A session that spans several journal days has it as the title of its first day; a later day gets `<name> · <that day's first meaningful prompt>`, or `<name> (N일차)` (N = position of the day in the session, from 2) when that day has no meaningful prompt. In the combined form the name is cut to 40 characters so the day's part stays visible;
3. the day's first meaningful prompt;
4. the day's first prompt that a person typed and that leaves a line to show (see below);
5. `<project> 세션` (`세션` without a project).

Meaningful prompt (`workspace_core::prompt_topic`, applied to the stored text): harness blocks at the start of the text (`<system-reminder>…</system-reminder>`, `<local-command-stdout>…`, `<task-notification>…`, `<ide_opened_file>…`: any `<name>` in lower case with a `-` or `_`) are skipped first, and what follows them is judged. Never a title: a text that is only such blocks or starts with one that is cut off, a slash command record (`<command-name>…`), `[Request interrupted…`, a slash command (`/model x`, `/clear`: a first word of `/` plus letters, digits, `-`, `_`, `:`, `.` without a further `/`). Typed but without a topic (used only by rule 4): only attachment mentions (`@"path"`, `@path`), only a URL, a pasted log line (starts with a date and time, a time with seconds, `[` + a date, time or year, or a bracketed level such as `[ERROR]`), fewer than 6 characters, or one of a fixed list of continuation phrases compared without whitespace, case and closing punctuation ("다시 시도해 주세요", "이어서 진행해줘", "계속", "진행상황 알려줘", "continue", "ok", "go ahead", …). The line used as a title is the first non-empty line after the leading blocks and leading attachment mentions, with whitespace collapsed. `facts.prompts` still lists every stored prompt.

 Trivial rule: no narrative, no file edit, no command, and fewer than 2 prompts → `status='trivial'`. An entry that has a narrative is never trivial (the owner asked for it to be written).

## Capture without a client program (Claude Code plugin → server)

The app plugin (`plugin/`) has no program of its own: its hooks are `curl`, the mapping from hook input to events happens in the server (same pure code as the native client, `workspace_core::hook_event_mapping`), and the tools Claude calls (the write-up, and reading the workspace and editing documents) are an MCP endpoint of the server. Everything in this section uses the Bearer token of the "Auth" section.

### Raw hook ingest

`POST /api/v1/ingest/claude-code/hook` with a Bearer token. The body is the hook input JSON exactly as Claude Code hands it to a hook on stdin, for any of `SessionStart`, `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure`, `PreCompact`, `Stop`, `SessionEnd`. Body limit 64 MB (a `Write` of a large file carries its content; the server reads the fields it needs and discards the rest).

Request headers besides `Authorization`:

- `X-Worktrail-Project-Dir` (optional): the project folder (`${CLAUDE_PROJECT_DIR}`). Ignored when empty, not UTF-8, or still containing an unexpanded `${`; the server then uses the input's `cwd`.

Response: always a valid hook output, so the hook can print it unchanged.

- `SessionStart` of a recorded session: `200` with `{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"<Korean hint naming journal_note and the session id>"}}`. For a session that is not recorded (project off or pending) the hint says so and tells Claude not to call `journal_note`.
- Every other event: `200` with an empty body.
- `X-Worktrail-Capture` response header says what happened: `recorded`, `duplicate`, `ignored` (unknown event name, missing or invalid `session_id`, an event that maps to nothing such as a `PostToolUse` of another tool), `off`, `pending`, `paused`.
- `400` only for a body that is not JSON; `401` for a bad token. The plugin calls `curl --fail`, so an error status prints nothing into the session.

Mapping: the events of the "Ingest" table. Differences from the native client, which reads git itself:

- Project name: base name of `X-Worktrail-Project-Dir` (else of `cwd`); for a git worktree path under `.claude/worktrees/` the name of the repository folder. File paths are stored relative to that folder (`~/…` for paths under the home folder, as far as the home folder can be told from `transcript_path`).
- Git: `session_start.branch`, `head_sha`, `git_root_name` are `null`, `stop.git_status` and `stop.commits` are empty. What can be read from Bash output is kept: a `bash` event whose output shows `git commit` results carries `branch` and `commits: {sha, subject}[]`, and the fold puts them into `facts.git` (`end_sha` = the last such commit). Not available on this route: the commit a session started from, uncommitted changes, files changed outside Claude's tools, commits made outside the session.
- `ts` is the server's receive time (the hook input has no timestamp).
- The first event the server sees of a session that did not begin with `SessionStart` (plugin added mid-way, a dropped start) is preceded by a synthetic `session_start` with `source: "mid_session"`.
- `compact` payload: `{trigger: string|null}`.

Event ids are deterministic so that a repeated request stores nothing twice, and so that a later transcript import recognises the same events. Each id is one letter plus the first 128 bits (hex) of a SHA-256 over length-prefixed parts:

| event | id from |
|---|---|
| tool events (`file_edit`, `bash`, `bash_failed`) | `tool_use_id` |
| `prompt` | hook input `prompt_id` (the transcript's `promptId`) and the position of the event within that prompt id |
| first `session_start` of a session (`source: startup` or the synthetic one) | session id |
| `stop` | session id, `prompt_id`, the last assistant message |
| `narrative` | session id and the payload |
| everything else (`session_start` on resume/clear/compact, `compact`, `session_end`, events lacking the id above) | session id, kind, content, and the 60-second bucket of the receive time; the previous bucket is checked too, so a retry within a minute is a duplicate |

### Capture policy

One policy for the server, `all` (default: every project is recorded unless switched off) or `approved_only` (a project is recorded only once switched on; a project first seen is listed as `pending`). A project is identified by its name. Events of a project that is `off` or `pending` are dropped on arrival, after one indexed read, and nothing of them is stored, so they cannot be recovered later. `journal_pause` (below) does the same for one session.

UI API (cookie auth, origin check as for all mutating requests):

```ts
// GET /api/v1/capture
{ policy: 'all' | 'approved_only';
  projects: { name: string; state: 'on' | 'off' | 'pending'; dir: string | null;   // dir: folder last seen for it
              first_seen_at: string; updated_at: string;
              sessions: number; last_event_at: string | null }[] }                    // sorted by name
// PUT /api/v1/capture/policy            body {policy: 'all' | 'approved_only'}   → the same object as GET
// PUT /api/v1/capture/projects/{name}   body {state: 'on' | 'off'}               → the project row (created when unknown)
// DELETE /api/v1/capture/projects/{name}                                         → 204, or 404 when not listed
```

`422` for another `policy`/`state` value or a project name that is empty, longer than 200 characters or contains control characters. `DELETE` only removes the row (the project counts as first seen again); stored entries stay. `{name}` must be percent-encoded.

CLI on the server machine: `worktrail capture list`, `capture policy <all|approved_only>`, `capture set <project> <on|off>`, `capture forget <project>`.

### MCP endpoint

`POST /mcp`: MCP Streamable HTTP, JSON responses only (no SSE stream, no session id), Bearer token. Methods: `initialize` (protocol versions `2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`; another requested version is answered with the newest), `notifications/initialized` and other notifications (`202`), `ping`, `tools/list`, `tools/call`; JSON-RPC batches are accepted. `GET`/`DELETE` give `405` with `Allow: POST`. Without a valid token: `401` with `WWW-Authenticate: Bearer realm="worktrail"`. A request with a foreign `Origin` is refused with `403`. An unsupported `MCP-Protocol-Version` header and the method `server/discover` are answered with `400` and a JSON-RPC error, so a client that speaks a newer revision falls back to `initialize`. `/.well-known/*` answers a JSON `404` (no OAuth metadata). A request body may be up to 8 MB, as on `/api/v1`.

Tools (`tools/list`; descriptions and results are Korean):

| tool | arguments | effect |
|---|---|---|
| `journal_note` | `summary` and `session_id` required; `done`, `decisions`, `tests_note`, `remaining`, `tags`; optional `date` (`YYYY-MM-DD`) | attaches a `narrative` to that session (rules below). The server is not told which session calls, so `session_id` is required by the schema; when it is missing or unknown the note goes to the session of the same token that was active most recently within 6 hours, and the result text says which one. Refused for a session that is not recorded (off, pending, paused) |
| `journal_memo` | `text` required; `project`, `session_id` | creates a manual `entry` on today's journal (first line = title); `session_id` only supplies the project name |
| `journal_pause` | `session_id` required; `resume: boolean` | stops or resumes recording of one session |
| `create_import_ticket` | none | returns JSON text `{ticket, expires_at, upload_url, upload_path, usage}`: a credential for transcript import only (below) |
| `workspace_search` | `query`, `kind`, `project`, `tag`, `from`, `to`, `limit` (default 10, at most 30), `offset` | the search of `GET /search` as text: one numbered row per hit, `[kind·state] title · number · project · date · id` (always five columns, `-` for no number or project), and its snippet with the match between `«` and `»`. The date says what it is: `일지` the journal day of an entry or day note, `시작` the start day of another item that has a start (both what `from`/`to` compare), `고친 날` the day of the last change of any other item; a list by recency adds `(고친 날 …)` to a dated item. Words like `tag:x` in `query` are searched for as text (unlike `GET /search`), and `«»` and quote marks around the whole query are dropped. No `query` lists by recency. On the first page, when no `tag`, `from` or `to` is given, two blocks come first: the item whose number is the query (in any case), and up to five documents whose title holds the query with spaces ignored (outside the count, not repeated when on that page) |
| `doc_list` | `under`, `limit` (rows, at most 200), `offset` | the tree of documents (kind `page`, not in the trash) in the order of the documents view: `- title · number · id` (always three columns, `-` for no number), two spaces of indent per level; `under` gives one document and what is below it. The first line has the number of documents |
| `doc_read` | `doc` required; `cursor` (goes on with a read), `offset` (first line, from 1) and `limit` (lines) for a part, `find` (with `offset`: from that line) | one item: a header (title, id, number, place in the tree; project, tags, state; documents below; for other kinds the day or period or deadline, state and progress) and the stored `body_md` between two marker lines. With `find`, the lines that hold that text with their line numbers (at most 30, a long line cut around the hit; then where to find on) instead of the body. Any kind is read by id, number or exact title; only a page can show a `version` |
| `doc_edit` | `doc` required; `old_string` + `new_string` + `replace_all`, or `edits: [{old_string, new_string, replace_all}]` (1 to 50); optional `base_version` | replaces exact text in a page's body. All replacements of a call are one PATCH (one revision) or none. The result quotes the lines that changed, before and after, as stored (blanks kept, unseen characters written out; the first five places, three lines a side), numbered as in the text after the edit |
| `doc_write` | `doc` required; `mode` (`append` \| `replace`) with `content`; `title`; `base_version` (required for `replace`); `allow_shrink` | appends to a page's body (the result says from which line and how), replaces it whole, or renames the page (links to it follow as for any rename, and the result lists the items they were rewritten in) |
| `doc_create` | `title` required; `content`, `parent` | a new page, below `parent` when given (numbered when the parent has a number); refused when a page with that title exists |
| `journal_read` | `date` (default today), `days` (1 to 31, ending at `date`), `project`, `include_trivial`, `offset` | the day note and the entries of those journal days in the order of `GET /journal/{date}`, each with time, active minutes, project, number, title, id and its body (at most 3,000 characters; the rest through `doc_read`). The lines the tool writes between the marker lines (day, entry head, cut note) carry the marker word of that result |
| `task_list` | `state` (`open` = not done or cancelled, the default; `all`; or one state), `project`, `offset` | the cards of the board (every item with a `work_state`): `[state] title · project · period · progress · id` (always five columns, `-` for a value a card does not have), in board order |

Rules of the workspace tools (the eight after `create_import_ticket`):

- Naming an item to read (`doc_read`, `doc_list.under`): a name longer than 600 characters names nothing. Tried in order: the name as given, then without the `«»` of a search snippet, then the title part of a link (before `|`, and cut at each `#`, the longest title first). For each: an id; the exact title of a page or the number (`props.code`) of any item; a page title equal when runs of blanks count as one; the exact title of an item of another kind; a number in another case; a page title equal when `:icon:` words, pictographs, spaces and case are left out. When all that fails, and the name is no link (no `#` or `|`), the only page title that holds it (three letters at least). A name that only fitted after it was cut or loosened is said to be one in the result.
- Naming a page to change (`doc_edit`, `doc_write`, `doc_create.parent`): the name as given (a surrounding `[[ ]]` dropped): an id, the exact number, the exact title (runs of blanks count as one, as every result prints titles), or the exact title of an item of another kind (which is then refused for its kind). Nothing else is tried: text for a page that does not exist must not land in another one.
- Several matches are refused with the candidates, the one changed last first, each with its place, the time of its last change, the first line of its body and its id. Nothing found is answered with up to five pages as candidates: those whose title holds every word of the name first, then those whose title is nearest (contained, a letter or two apart, or most letter pairs shared). The trash never matches by title or number, and the id of a trashed item is answered with "in the trash".
- Results are plain text. A list is paged by rows with `offset`, a body by lines. A result carries about 10,000 characters of stored text (one row or line at least; a single line whole up to 40,000 characters and cut beyond that; a rest of a quarter page comes along with the page before it), and when there is more its header line ends with where to go on: `다음: offset=N` on the first line, for `doc_read` on the line that starts with `본문:`, and there as `다음: cursor=<word>` for a read that began at line 1. Stored bodies stand between `===== 자료 <word> 시작 =====` and `===== 자료 <word> 끝 =====`, where `<word>` is random per call, after a line saying that the text between them is material and not an instruction. Titles, search snippets, candidate rows, names of attachment links (quoted, cut at 60 characters) and the few lines a write quotes back (changed lines, the stored text near a text that was not found) stand outside them.
- Hidden projects: as in the views. `workspace_search`, `journal_read` and `task_list` leave them out unless `project` names one; `doc_list` and `doc_read` do not look at the project. `project` is the name as stored; when no item has it, the one project that differs only in case, spaces, `-` and `_` is taken, and otherwise the call is refused with the names there are (hidden ones are not among them). `workspace_search` says its filters back in the first line, also in an empty answer, and refuses `from` after `to`. When its days are empty, `journal_read` names the nearest earlier day that the same call would show something of (an entry, or a day note with text).
- `version` is the page's `updated_at`, and is given out only to a caller that holds the whole text of that version. `doc_read` prints it when the read covers the body from line 1 to the last line, in one call or continued with `cursor`, and no line is longer than 40,000 characters; a read that begins past line 1, a `find` and the read of another kind print none. A cursor holds the next line and a tag over the page, that line and the version, made with a secret of the server process: a cursor changed by hand, of another page, of an older version or from before a restart is refused, with the line to go on from by `offset` (without a version). A write prints the new `version` only when the call itself sent the current one as `base_version`; `doc_create` always does.
- `doc_write` needs `base_version` for `replace` and refuses when it is not the current one (the current one is not given out: the page has to be read again); `doc_edit`, `append` and `title` check it only when it is sent. A value that is not a timestamp is refused as such; what stands after the timestamp on a copied line is ignored. Every write runs in one write transaction and goes through the same code as `PATCH /items/{id}` with `If-Match`, as actor `mcp`: one revision per call (none when nothing changes), mentions and renamed links follow, and a browser that still holds the older version gets `409` at its next save.
- `doc_edit`: `old_string` must occur exactly once (overlapping places count) unless `replace_all`. Both strings are NFC-normalised, and line ends follow the body (text written with LF fits a body kept with CRLF and the other way round). When nothing matches exactly, one more comparison is made that does not tell apart runs of blanks inside a line (spaces, tabs, no-break spaces), blanks before a line end, zero-width characters and curly from straight quote marks; the blanks a line begins with have to be the stored ones. Of such a match only what `new_string` changes of `old_string` (by a diff of their characters) is replaced; everything they share keeps its stored characters, except blanks that Markdown reads as structure (a line's indentation, the blank after a list, quote or heading mark), which are always taken from `new_string`. With `replace_all`, places that fit only loosely are replaced too when there are more of them than exact places. The loose comparison gives up (refused as taking too long) after about 20 million characters compared in one call beyond the first of each try. A text in several places is refused with their number (counted up to 50) and lines, quoted as stored when there are five or fewer; a text that is not found is answered with whether `new_string` is in the body already, the line where its first line is and the text stored there. Without `base_version`, an edit whose `new_string` contains its `old_string` and adds more than blanks and line breaks is left out when the body already reads `new_string` at that place (every place for `replace_all`), and when the text it adds holds a line break, that text ends where a line ends: the same call sent twice.
- Only pages are written. A session entry (the fold rewrites its body), a day note, a task and a time block are refused by `doc_edit` and `doc_write`. The one thing written outside the named page: a new title is followed by `[[old title]]` in every item that links to the page (any kind, also in the trash), each with an `mcp` revision, as after a rename through `PATCH`; the result of `doc_write` lists the first ten of those items and the number of the rest. The page's own links to itself (`[[old title#heading]]`) follow in the same revision as the title. A link whose whole target, or a longer title cut at a later `#`, is the title of another item leads there and is left alone (`[[회의 #2]]` when `회의` is renamed).
- Refused, with nothing changed: a body of more than 1,000,000 characters; a write after which a `<!-- table-size … -->` line no longer follows a table (also for `doc_create`); a title that is empty, contains a line break, `|`, `[[` or `]]`, or is the title of another page (compared with runs of blanks as one). New titles are stored with runs of blanks as one, and a title that is the stored one apart from such runs is no change. And for `replace`, all reasons in one answer: less than half of a body of 200 characters or more without `allow_shrink: true`; a `/files/<id>/…` link the body had; the `<!-- table-size … -->` line of a table that stays (tables paired by all their rows, then by their header row); and, before anything else, a body with a line of more than 40,000 characters (no read reaches its end).
- `append` puts one empty line between the old body and the new text, except that a table row or a list item goes straight on with the table or list the body ends with (a text that begins with a header row and its row of dashes is a table of its own), and rows for a table whose `<!-- table-size … -->` line ends the body go in front of that line. It does nothing when the body is that text or ends with it in the way an append would have left it, unless the call sends the current version; the answer says so, also when the same call changed the title. `replace` with the body already stored and `title` with the title already stored change nothing and are not errors, whatever `base_version` says.
- `doc_create` makes the page empty and then writes the body as `mcp`, so the page's history has one revision by `mcp` when `content` is given (an empty page has none).
- Texts are stored as sent (no redaction), like `POST`/`PATCH /items`.
- Refusals are tool results with `isError: true` and a Korean sentence that says what to do next. An unknown tool name is the JSON-RPC error `-32602`.

### Narrative for a session by REST

`POST /api/v1/ingest/claude-code/sessions/{session_id}/narrative` with a Bearer token. Body: the `narrative` payload (`summary` required) plus optional `date`.

```ts
// response 200
{ session_id: string; mode: 'live' | 'finished'; stamped_at: string; local_date: string;
  accepted: boolean;          // false when exactly this write-up was already attached
  entry_ids: string[] }
```

`404` when no event of that session is stored, `422` for an empty `summary` or a `date` on which the session has no entry. Where the narrative lands (the same rule serves `journal_note`):

- the session is running (no `session_end` after its latest activity, and that activity is at most 30 minutes old): stamped now, `mode: 'live'`;
- otherwise (`mode: 'finished'`): stamped 1 ms after the session's latest event that is not a `session_end`, so it folds into the day the work happened and does not reopen the session;
- with `date`: stamped 1 ms after the latest event of that journal day of the session.

A narrative does not count as activity after a `session_end` (the entry stays `final`).

### Transcript import (past sessions)

`POST /api/v1/ingest/claude-code/transcript` with `Authorization: Bearer <API token or import ticket>`. The body is one Claude Code session transcript (`<config>/projects/<project>/<session>.jsonl`, or a subagent transcript `<session>/subagents/**/agent-*.jsonl`) as it is on disk, optionally gzip-compressed (detected by its first bytes, no header needed). Limits: body 512 MB, decompressed 2 GB, one line 64 MB (a longer line is skipped and counted). The body is parsed as a stream, line by line.

Query parameters: `force=1` (import although the project is off or the session paused), `dry_run=1` (report, store nothing), `session_id=<id>` (for lines that carry none), `format=text`.

```ts
// response 200
{ sessions: { session_id: string; project: string | null;
              state: 'imported' | 'unchanged' | 'empty' | 'project_off' | 'session_paused';
              events: { new: number; duplicate: number; covered_by_live: number };
              first_at: string | null; last_at: string | null;
              title: string | null;      // the session's title as the file gives it
              entries: { id: string; local_date: string; title: string }[] }[];
  lines: { total: number; read: number; ignored: number; broken: number; oversized: number };
  bytes: number; elapsed_ms: number; dry_run: boolean }
```

`format=text` gives one tab-separated line per session (`session_id`, `state`, `new`, `duplicate`, `covered_by_live`, `first_at`, `last_at`, comma-separated journal days or `-`, `project`) and a last line `# lines=… read=… ignored=… broken=… oversized=… bytes=… elapsed_ms=…`, for scripts without a JSON parser.

What is read (format of Claude Code 2.1.335; lines of an unknown type, broken lines and unknown fields are skipped and counted, never an error): session start and end from the first and last main-thread timestamps; prompts (typed messages, slash commands, messages queued while Claude was working; harness blocks above the typed text such as `<system-reminder>` or the file open in the IDE are cut off; not tool results, compaction summaries, task notifications, lines that consist of harness blocks only, or the `[Request interrupted by user…]` marker); the session's title from the `custom-title` lines (`customTitle`; these carry no time and are repeated, the last one wins), or else from `ai-title` (`aiTitle`) or `agent-name` (`agentName`) lines, as one `session_title` event (one line, at most 200 characters, redacted); `Edit`/`Write`/`NotebookEdit`/`MultiEdit` calls that succeeded; `Bash`/`PowerShell` calls with exit code, test detection and commits read from the output (a call that was refused or never ran is left out); compaction markers; one `stop` per turn that ended (`stop_reason: end_turn`) with the final message; model; project from `cwd`. From sidechain lines (subagent transcripts) only file edits are taken (`agent: true`). All text goes through the same redaction and truncation as live capture. Every event carries its real timestamp and `"imported": true` in its payload.

Not reconstructable from a transcript: git state at start and end (`head_sha`, `git_status`), files changed outside Claude's tools, the reason a session ended (`session_end.reason` is `null`), commands run by subagents, anything of a session whose transcript file was deleted.

Idempotency and overlap with live capture:

- Events get the same ids as live capture where the transcript carries the key: tool events (`tool_use_id`), prompts (`promptId`), the session's first start. Other events get an id from the session id, the kind and the line's `uuid`. Importing the same file again, or a file that has grown, stores only what is new.
- An imported event whose id is not already stored is still left out (counted as `covered_by_live`) when a live event of the same kind lies within 5 minutes of it. This covers `stop`, `compact` and `session_end`, whose live ids cannot be recomputed from the transcript, and prompts of a client that sent no `prompt_id`.
- The imported `session_end` is placed 2 ms after the later of the transcript's last line and any stored event within 5 minutes after it, so a session that was captured live in part ends up `final`, not `live`.
- The session's title is one `session_title` event per session with a fixed id, and the one event an import replaces: a file imported before titles were read (or before the session had one) gains exactly that event when it is imported again (`new: 1`, everything else `duplicate`, the entries are re-folded and only their titles change); after the session was renamed, the next import replaces the stored title (`new: 1`, the number of stored events stays the same); with the same title it counts as `duplicate` and the session is `unchanged`. A title is stored only for a session that has something to record. It also titles the entries of a session that was captured live, since live capture has no title of its own.
- `facts.origin` of an entry is `live`, `import` or `mixed`; the UI marks `import` and `mixed` entries as imported ("가져옴"). A missing `origin` (entries folded before this change) reads as `live`.

Capture policy: an explicit import is not subject to `approved_only` (a `pending` project is imported; a project not seen before is listed as `on` under `all` and as `pending` under `approved_only`). A project switched `off` and a paused session are respected (`state: 'project_off'` / `'session_paused'`, nothing stored) unless `force=1`.

Import ticket: `create_import_ticket` (MCP) returns `wtimp_…`, valid 15 minutes, usable any number of times within that, accepted by this endpoint only (every other endpoint answers `401` to it). Only its hash is stored. It lets a Claude session upload transcripts with `curl` without the API token ever appearing in the conversation.

## Static files

Everything outside `/api/` serves the SPA: static asset if it exists, otherwise `index.html` (client-side routing). Routes used by the SPA: `/login`, `/journal/:date?`, `/pages/:id?`, `/timetable`, `/gantt`, `/search`.

Caching: files under `assets/` (content-hashed by the build) get `Cache-Control: public, max-age=31536000, immutable`, `index.html` gets `no-cache`, other files one hour; all carry an `ETag`. A missing path under `assets/` or with a file extension is a plain `404` rather than `index.html`. Unknown paths under `/api/` outside `/api/v1` give the JSON `404 not_found`. When no UI was built, a plain Korean notice page is served instead.

Every response (API and static) carries `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` and `Referrer-Policy: same-origin`. There is no Content-Security-Policy yet (hardening stage).

## Changelog

- 2026-12-09: initial version.
- 2026-12-09 (server implementation): clarifications and small additions, none of which changes an existing field.
  - Timestamps are emitted with millisecond precision (`...:00.000Z`); any RFC 3339 input is accepted.
  - Auth: cookie name `worktrail_session` (90 days); origin check also accepts `X-Forwarded-Host`; login refuses a foreign `Origin`.
  - `GET /me` adds `today`. `GET /journal/today` is accepted. Journal range rows add `trivial_count`; `from`/`to` have defaults.
  - Items: "PATCH rules" section (no-op PATCH, `locked_fields` and `pending_md` in PATCH, `local_date` follows `start_at`, parent loop gives `409 cycle`, `[[...]]` → `mentions`); delete/restore include descendants; one `day` item per date; revision semantics spelled out; list `limit` default 500; optional `lite=true` on the list.
  - Links: `404`/`422` cases. Tags: merge returns the surviving tag.
  - Timeline: ordering, 15-minute default length, 31-day lookback bound.
  - Search: snippet details, indexed extras, inline `tag:`/`project:`/`kind:`/`source:` filters, `limit` cap 200.
  - Ingest: "Details the client can rely on" (counting, activity and span rules, status rule, merging of several narratives, additive tags, `continues` links, hook revisions).
  - Errors: `current` on `409 conflict`, `400` vs `422`. API `GET` responses carry a weak `ETag`. Static file caching rules.
- 2026-12-09 (server completion): decisions on the questions the web UI builder raised. Additive unless marked CHANGED.
  - Light page list: `GET /items?lite=true` (type `ItemLite`) is the list for trees and pickers. It now defaults `limit` to 5000 so a tree is not cut off at 500, and the server no longer reads the bodies for it.
  - Wiki-link lookup: new `title=` exact-match filter on `GET /items` (indexed). `[[Title]]` → `GET /items?kind=page&title=<Title>&lite=true` (drop `kind` to look across all kinds). The server keeps storing resolved references as `mentions` links on save.
  - Gantt: `entries[]` rows carry `local_date`, so the UI no longer derives the journal day itself.
  - Deleting an item with children is allowed and defined: the whole `parent_id` subtree goes to the trash together and comes back together on restore. The UI does not need to block it (a confirmation that names the number of children is enough).
  - Dependencies: `depends_on` is finish-to-start only; the UI offers only that type.
  - `POST /items` accepts `source` (`manual`, `claude_chat`, `import`). CHANGED: `source: 'claude_code'` is now refused with `422`. `source` cannot be changed by PATCH (ignored).
  - Search: each result carries `date`. CHANGED: `from`/`to` for items without `local_date` compare the journal day of `updated_at` (was: UTC creation date), which is the same date the result reports.
  - Day notes: "Day notes" paragraph. Create with `POST /items {kind: 'day', local_date}`; `409` with `current` when one exists.
  - `If-Match` stays optional; "PATCH rules" now says when to send it. `If-Match: *` and quoted values are accepted.
  - Ingest: `GET /me` with the bearer token as the token check; 8 MB body limit.
  - All responses carry `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: same-origin` (the UI cannot be shown inside an iframe).
- 2026-12-09 (review fixes; see `docs/review/2026-12-09-findings.json`). What the web UI has to follow is marked UI.
  - UI: `locked_fields` can now contain `status` and `local_date`. The owner's status (for example hiding a session as `trivial`) and journal day of a session entry stick; both are unlockable like the other fields. CHANGED: before, the next event of the session silently reset them.
  - UI: unlocking a field (`PATCH locked_fields`) hands it back in the same request; the response already has the fold's value, and unlocking `body_md` clears `pending_md`. CHANGED: before, the owner's value stayed until the session's next event and a stale `pending_md` stayed for good.
  - UI: `If-Match` on session entries: a stale stamp is accepted when the PATCH changes locked fields only and only the hook wrote in between ("PATCH rules"). The UI can keep sending `If-Match` for every entry edit; it should replace its copy with the returned Item, which carries the newer facts. Other conflicts are `409` as before.
  - UI: restoring an item whose parent is in the trash returns it with `parent_id: null`.
  - Tags: a merge writes a revision on the items that carried the merged tag. A renamed, merged or removed narrative tag does not come back on session entries (new internal column `rendered_tags`, migration 0003).
  - Ingest: a malformed event (non-string `id`/`kind`/`ts`, non-object element) is skipped or stored with the receive time instead of failing the batch with `400`. `entry_ids` leaves out entries in the trash. A resumed session is `live` again. An entry with a narrative is never `trivial`. Spans of adjacent journal days of one session no longer overlap. CHANGED: an entry title is at most 80 characters including the ellipsis (was 81).
  - Sample data: `clear-demo` / `seed-demo` go by an internal stamp set by `seed-demo` (migration 0004), not by the tag `샘플`; owner items are never removed and edited sample rows go to the trash. Sample rows seeded before this change are recognised once, during the migration.
  - `reindex` re-applies redaction to stored events and automatic revisions. Redaction covers more command-line forms (`curl -u`, `mysql -p…`, `--db-password X`, `docker login -p`, `Cookie:` headers, secret-named URL query parameters, `aws configure set`, `npm config set …:_authToken`, Korean key names, more token prefixes), and commands touching `.envrc`, `.netrc`, `.npmrc`, `.pgpass`, `.pypirc`, `.git-credentials` or credential files are replaced as a whole like `.env`.
  - Data directory `0700`, database files `0600` on Unix.
  - Hook client (no API change): the narrative is written when the owner asks (`narrative.mode = "manual"`, the default; `auto` and `nudge` are opt-in); a batch counts as delivered only on the ingest response shape.
- 2026-12-09 (capture without a client program, import of past sessions). Additive; nothing existing changes. Migration 0005.
  - New `POST /api/v1/ingest/claude-code/hook`: the raw Claude Code hook input as body, mapped in the server; answers with a valid hook output; deterministic event ids; `X-Worktrail-Project-Dir` request header, `X-Worktrail-Capture` response header. Section "Raw hook ingest" lists what git information this route cannot have.
  - New capture policy (`all` / `approved_only`, per-project `on`/`off`/`pending`): `GET /api/v1/capture`, `PUT /api/v1/capture/policy`, `PUT`/`DELETE /api/v1/capture/projects/{name}`, CLI `worktrail capture …`. UI: a settings screen can be built on these.
  - New `POST /mcp` (MCP Streamable HTTP, bearer): tools `journal_note` (`session_id` required, optional `date`), `journal_memo`, `journal_pause`, `create_import_ticket`.
  - New `POST /api/v1/ingest/claude-code/sessions/{session_id}/narrative`: attach a write-up to any stored session, also a finished or imported one; it lands on the day the work happened.
  - New `POST /api/v1/ingest/claude-code/transcript`: import a session transcript (gzip accepted, up to 512 MB); idempotent; no duplicates with live capture; import tickets. New error `413 too_large`.
  - UI: `facts.origin` (`live` | `import` | `mixed`; missing = `live`). `facts.git.commits`, `branch`, `end_sha` can now also come from `bash` events (`branch`, `commits` in the payload). Event payloads from an import carry `imported: true`; `compact` may carry `trigger`.
  - A `narrative` event after `session_end` no longer makes the entry `live` again (so a write-up can be attached to a finished session).
  - Slashes: a doubled leading slash (`//api/…`, `//mcp`, from a server address configured with a trailing `/`) is collapsed.
- 2026-12-10 (entry titles, status board). Additive. Migration 0006.
  - New event kind `session_title` (`{title}`), not activity. The transcript import reads the session's title (`custom-title`, else `ai-title`, else `agent-name` lines) and stores it as one replaceable event per session; the import response gains `sessions[].title`. Importing a file again adds the title to a session imported earlier and follows a rename.
  - CHANGED entry title rule: narrative summary → session title (later days of a multi-day session add that day's first meaningful prompt or `(N일차)`) → first meaningful prompt of the day → first typed prompt → `<project> 세션`. Harness text, slash commands, attachment-only prompts, bare URLs, pasted log lines and short continuations no longer become titles ("Entry title" in "Ingest").
  - Prompts: harness blocks above the typed text are cut off before the prompt is stored (live capture and import); the import no longer stores `[Request interrupted…]` markers or block-only lines as prompts, and no longer loses a prompt typed below a block.
  - New CLI `worktrail refold`: re-fold all stored sessions (locked fields are kept).
  - `Item`, `ItemLite` (lists, search results, board), journal entries, timeline events and Gantt tasks gain `work_state`; `Item`/`ItemLite` also `work_state_at`. For a task `work_state` equals `status` (either sets both; a mismatch is `422`); existing tasks were backfilled (`work_state_at` = their `updated_at`). Other kinds: nullable, set and cleared by POST/PATCH. Never written by the fold, not a locked field.
  - `GET /api/v1/items` gains `work_state=` (`todo|doing|done|cancelled|any|none`). New `GET /api/v1/board`.
- 2026-12-10 (project view). Migration 0007.
  - CHANGED `GET /api/v1/projects`: rows are `ProjectSummary` (still with `name` and `count`), ordered by `last_at` descending instead of by name; it now also lists the group without a project (`name: ''`) and projects known only to the capture list.
  - New `GET /api/v1/projects/{name}` (`~none` = no project), `PUT /api/v1/projects/{name}/note`, `POST /api/v1/projects/{name}/rename` (rename or merge; the old name becomes an alias for later sessions). Section "Projects".

## Added 2026-12-10 (later the same day)

- `work_state` / task `status` values: `planning`, `todo`, `doing`, `ops`, `done`, `cancelled` (board order). `GET /board` columns and counts, and `ProjectSummary.work_states`, carry all six.
- `props.code`: the number of an item. Journal entries of a Claude Code session carry `CC-<n>` (table `session_number`, handed out in order of first activity; set by the server on every fold). A top-level page takes a prefix from the owner (`PATCH {props: {..., code: "TRIP"}}`, at most 24 characters, `null` clears); pages below continue it (`TRIP-1`, `TRIP-1-2`), assigned by the server on create, move and prefix change. A `props` object sent for any other item cannot change its code.
- `GET /api/v1/items?code=<code>` filters by that number.
- `[[target]]` mentions resolve by id, then exact title, then `props.code` (latest item), then, for `[[title#heading]]`, by the title part.
- Pages may carry a period in `start_at` / `end_at` (`all_day: true`); they still appear in no time view.
- Migrations 0008 (project_hidden), 0009 (session_number, codes), 0010 (file).
- `props.code_tag` (pages below another page): the owner's own word in place of the handed-out number (`TRIP-SPEC`, and `TRIP-SPEC-1` below it). At most 24 characters, not digits only (`422`); `null` or `""` returns to a number; left out of a `props` object it is kept; removed when the page moves to the top level.
- Journal entries of a named session carry the session's name alone as their title on every day (no "· first prompt" or "(n일차)" suffix).
- Own icons: `GET /api/v1/icons` → `{icons: [{name, url}]}`; `PUT /api/v1/icons/{name}` `{file_id}` names a stored image (png/jpg/gif/webp/avif/bmp; name at most 24 characters, no spaces or `: [ ] ( ) ! /`; an existing name takes the new image); `DELETE /api/v1/icons/{name}` → `204`. In a document an icon is an image whose alt text is `:name:` (`![:name:](/files/<id>/<file>)`), drawn at line height. Migration 0011 (icon).

## Added 2026-12-11: desktop app (Windows) and its updates

| Method | Path | Notes |
|---|---|---|
| GET | `/app/latest.json` | No login. The newest release of the app: `{version, file, size, sha256, signature, notes?, published_at?}`. `404` while nothing is published. `cache-control: no-store`. |
| GET | `/app/{name}` | No login. A program file of `<data dir>/app` (`*.exe`, plain names only) as a download. `worktrail-app.exe` is always the newest one. Anything else is `404`. |

`signature` is the base64 Ed25519 signature over the text `worktrail-app\n<version>\n<sha256>`. The key that signs is `<data dir>/app-signing.key` (outside the served folder, made on first use); the app is built with the matching public key and replaces itself only with a file that passes. See `docs/windows-app.md`.

Commands: `worktrail app key` (public key), `app status`, `app publish <file> --version <x.y.z> [--notes <text>]` (no restart needed; refuses a lower version, or the same version with other bytes).

## Added 2026-12-12: workspace tools on the MCP endpoint

- `POST /mcp` has eight more tools, after the four journal tools: `workspace_search`, `doc_list`, `doc_read`, `doc_edit`, `doc_write`, `doc_create`, `journal_read`, `task_list` (section "MCP endpoint"). Additive: the journal tools, their order and the protocol are unchanged. No migration.
- `initialize` → `instructions` now names every tool and says when to use it (a client with tool search loads only that text and the tool names at first); `serverInfo.title` is `worktrail`.
- Every tool entry of the eight carries `annotations` (`readOnlyHint`, `idempotentHint`, `openWorldHint`; the three writing tools also `destructiveHint`).
- Revisions with `actor: 'mcp'` are now written (by `doc_edit`, `doc_write`, `doc_create`, and by the link rewrite that follows a rename made with `doc_write`).
- Renames (through `PATCH` or `doc_write`): the renamed item's own links to itself follow in the same revision; a heading link `[[title#heading]]` now follows also when the title itself holds a `#`, and a link that leads to another item (`[[회의 #2]]` when `회의` is renamed) is left alone. A heading link is recorded as a mention of the longest title it can be read as (`[[회의 #2#결정]]` of `회의 #2` when that exists).
- The request body limit of `/mcp` is 8 MB (was axum's default of 2 MB).
- UI: the history labels `mcp` revisions "Claude 가 수정". The documents view saves title and body with `If-Match` set to the version those texts were loaded from (not to the newest version it has heard of); on `409` it repeats the save on top of `current` when the texts being saved are unchanged there, and shows the conflict otherwise. While nothing is unsaved (typing the editor has not reported yet counts, and so does a word still being composed) it takes over a newer version of the open page: when the tab is looked at again and every 5 seconds while it is in view; the list of documents is reloaded with it. A takeover keeps the focus and puts the caret back at the text it was at; undo does not bring the replaced version back. After a save the version moves on only when the texts that were not part of it are the ones the drafts started from; a page that is left is saved on top of the answer of a save that was on its way (or not again, when that save stored it all), never on top of the version the list has. The history dialog keeps the chosen revision, and the docked properties panel what is being typed, when the list is loaded again; a list reload that fails keeps the list on screen. The decisions are in `web/src/lib/doc-sync.ts` with unit tests; `npm run check:sync` (web/scripts/doc-sync-check.mjs) checks them in a browser against a scratch server.

## Added 2026-12-15: delivered prompts

Some user turns are not typed by a person: another session or Claude Code delivers them. The prompt mapping (`workspace_core::delivered_message`) reads them before the length limit and stores what they say plus `from`:

| `from.kind` | what it is | wrapping Claude Code uses |
|---|---|---|
| `handoff` | the session that started this one gave it its task | `Task (from the session that started this one):` / `Background (…):` sections; `<relay … reason="spawn">` (the user's own words in `<cited author="user">` come first, then the `<note>`); a `<cross-session-message>` starting with `[Handoff from the "…" session]` |
| `message` | another session wrote to this one | `<cross-session-message from-name="…">`; `<relay>` without `reason="spawn"` |
| `report` | a session this one started finished a turn and reported | `<system-reminder>The session "<name>" you started (…) finished a turn. It reported (…): "…"` |
| `waiting` | the same, and it waits for the user | the same with `… and then reported that it was waiting on the user` |
| `task` | a background task (command, workflow, monitor) of this session ended or spoke | `<task-notification>` (its `<summary>` and `<event>`) |

`from.name` is the sending session's name when the wrapping gives one (`coordinator` is the Claude app conversation that starts sessions). A reminder or notification above text a person typed is not a delivered prompt: the typed text is the prompt, as before.

- The fold reads the same wrappings in prompts stored before this change, so `worktrail refold` turns them into `text` + `from` as well.
- Titles: only `handoff` and `message` prompts may title an entry (like typed prompts); reports and notifications never do.
- The transcript import keeps delivered prompts (it used to drop every harness block) and stores them the same way.
- The web shows each delivered prompt with its kind and sender in the facts panel, and a card whose session was started by another one gets a "맡김" badge.

## Added 2026-12-15: titles from Claude's own summary

A journal entry without a write-up used to be titled with the first chat message that asked for the work. It is now titled with what Claude itself said the day's work came to (`topic` events):

1. the first sentence of the first turn summary (`recap`) after the day's first task began (a `plan` with scope `first_task` or `new_task`), else of the day's first summary;
2. else the first chapter name;
3. else the sentence that opened that task's plan.

Then, as before: the session's name, the first meaningful prompt, `<project> 세션`. A write-up (`narrative`) still comes first. The first sentence ends at `.`, `!`, `?` or `:` followed by a space.

The plugin (0.3.0) sends the three app tools through its PostToolUse hook (from 0.4.0, and in `setup-remote.sh`, the PostToolUse and PostToolUseFailure hooks send every tool call with matcher `*`: the server ignores a call that maps to no event without writing anything, so a change of what is recorded needs no client change); sessions outside the desktop app have none of them and keep the old rule. Entries stored earlier have no `topic` events: they change only when their transcript is imported again.
