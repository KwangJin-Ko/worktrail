-- kjko's workspace schema v1 (design section 6).
-- Timestamps are TEXT in the fixed form YYYY-MM-DDTHH:MM:SS.mmmZ (UTC), so they compare
-- correctly as strings. Dates are YYYY-MM-DD in the owner's time zone.

CREATE TABLE item (
    pk             INTEGER PRIMARY KEY,           -- rowid; FTS content_rowid
    id             TEXT    NOT NULL UNIQUE,       -- ULID, the public id
    kind           TEXT    NOT NULL CHECK (kind IN ('page', 'task', 'block', 'entry', 'day')),
    title          TEXT    NOT NULL DEFAULT '',
    body_md        TEXT    NOT NULL DEFAULT '',
    search_extra   TEXT    NOT NULL DEFAULT '',   -- tag names, project, file paths, commit subjects
    parent_id      TEXT    REFERENCES item (id) ON DELETE SET NULL,
    start_at       TEXT,
    end_at         TEXT,
    all_day        INTEGER NOT NULL DEFAULT 0,
    local_date     TEXT,
    status         TEXT,
    progress       INTEGER,
    project        TEXT,
    props          TEXT    NOT NULL DEFAULT '{}', -- JSON object, user-defined properties
    facts          TEXT,                          -- JSON, machine-owned facts of a session entry
    pending_md     TEXT,
    rendered_md    TEXT,                          -- last body rendered by the fold (internal)
    active_minutes INTEGER NOT NULL DEFAULT 0,    -- denormalised for journal and gantt sums
    source         TEXT    NOT NULL DEFAULT 'manual',
    source_ref     TEXT,
    locked_fields  TEXT    NOT NULL DEFAULT '[]', -- JSON array of field names
    sort_key       REAL,
    created_at     TEXT    NOT NULL,
    updated_at     TEXT    NOT NULL,
    deleted_at     TEXT
);

-- Journal: entries and the day note of one date, ordered by start time; also prev/next day.
CREATE INDEX item_kind_date ON item (kind, local_date, start_at);
-- Timetable: blocks and entries overlapping a window.
CREATE INDEX item_kind_start ON item (kind, start_at, end_at);
-- Gantt and project filters.
CREATE INDEX item_kind_project ON item (kind, project);
-- Page tree and task hierarchy.
CREATE INDEX item_parent ON item (parent_id) WHERE parent_id IS NOT NULL;
-- Recency lists (search without text, short-term LIKE scan).
CREATE INDEX item_updated ON item (updated_at);
-- Upsert key of auto entries.
CREATE UNIQUE INDEX item_source_ref ON item (source, source_ref) WHERE source_ref IS NOT NULL;
-- One day note per date.
CREATE UNIQUE INDEX item_day_unique ON item (local_date) WHERE kind = 'day' AND deleted_at IS NULL;

CREATE TABLE tag (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL UNIQUE,
    color TEXT
);

CREATE TABLE item_tag (
    item_pk INTEGER NOT NULL REFERENCES item (pk) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tag (id) ON DELETE CASCADE,
    PRIMARY KEY (item_pk, tag_id)
) WITHOUT ROWID;

CREATE INDEX item_tag_by_tag ON item_tag (tag_id, item_pk);

CREATE TABLE link (
    src TEXT NOT NULL REFERENCES item (id) ON DELETE CASCADE,
    dst TEXT NOT NULL REFERENCES item (id) ON DELETE CASCADE,
    rel TEXT NOT NULL CHECK (rel IN ('depends_on', 'logs', 'mentions', 'continues')),
    PRIMARY KEY (src, rel, dst)
) WITHOUT ROWID;

CREATE INDEX link_by_dst ON link (dst, rel, src);

-- Append-only edit history. A row holds the item as it was BEFORE a change.
CREATE TABLE item_rev (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    item_pk  INTEGER NOT NULL REFERENCES item (pk) ON DELETE CASCADE,
    rev_at   TEXT    NOT NULL,
    actor    TEXT    NOT NULL CHECK (actor IN ('user', 'hook', 'mcp')),
    snapshot TEXT    NOT NULL                       -- JSON Item
);

CREATE INDEX item_rev_by_item ON item_rev (item_pk, id);

-- Redacted raw events of Claude Code sessions: the archive the entries are folded from.
CREATE TABLE session_event (
    id          TEXT PRIMARY KEY,                   -- client ULID; duplicates are ignored
    session_id  TEXT NOT NULL,
    ts          TEXT NOT NULL,
    kind        TEXT NOT NULL,
    payload     TEXT NOT NULL,                      -- JSON
    received_at TEXT NOT NULL
) WITHOUT ROWID;

CREATE INDEX session_event_by_session ON session_event (session_id, ts, id);

-- Exactly one account.
CREATE TABLE user (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    username      TEXT NOT NULL,
    password_hash TEXT NOT NULL,                    -- argon2id PHC string
    updated_at    TEXT NOT NULL
);

CREATE TABLE api_token (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    token_hash   TEXT NOT NULL UNIQUE,              -- hex SHA-256 of the token
    created_at   TEXT NOT NULL,
    last_used_at TEXT
);

-- Browser sessions. Only the SHA-256 of the cookie value is stored.
CREATE TABLE session (
    id_hash      TEXT PRIMARY KEY,
    created_at   TEXT NOT NULL,
    expires_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
) WITHOUT ROWID;

-- Full-text index (trigram: substring search for 3+ characters, Korean included).
CREATE VIRTUAL TABLE item_fts USING fts5 (
    title,
    body_md,
    search_extra,
    content = 'item',
    content_rowid = 'pk',
    tokenize = 'trigram'
);

CREATE TRIGGER item_fts_ai AFTER INSERT ON item BEGIN
    INSERT INTO item_fts (rowid, title, body_md, search_extra)
    VALUES (new.pk, new.title, new.body_md, new.search_extra);
END;

CREATE TRIGGER item_fts_ad AFTER DELETE ON item BEGIN
    INSERT INTO item_fts (item_fts, rowid, title, body_md, search_extra)
    VALUES ('delete', old.pk, old.title, old.body_md, old.search_extra);
END;

CREATE TRIGGER item_fts_au AFTER UPDATE OF title, body_md, search_extra ON item BEGIN
    INSERT INTO item_fts (item_fts, rowid, title, body_md, search_extra)
    VALUES ('delete', old.pk, old.title, old.body_md, old.search_extra);
    INSERT INTO item_fts (rowid, title, body_md, search_extra)
    VALUES (new.pk, new.title, new.body_md, new.search_extra);
END;
