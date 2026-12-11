-- Raw hook capture (the app plugin posts hook input with curl), the owner's per-project
-- capture policy, and short-lived upload tickets for transcript import.

-- One row per setting. `policy`: 'all' (default when the row is missing) or 'approved_only'.
CREATE TABLE capture_setting (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- Projects the raw hook route has seen, by name (folder name of the project root).
--   on      events are recorded
--   off     the owner switched the project off; events are dropped
--   pending first seen under policy 'approved_only'; events are dropped until switched on
CREATE TABLE capture_project (
    name          TEXT PRIMARY KEY,
    state         TEXT NOT NULL CHECK (state IN ('on', 'off', 'pending')),
    dir           TEXT,                  -- project folder as last reported (display only)
    first_seen_at TEXT NOT NULL,
    updated_at    TEXT NOT NULL          -- when the state was last set
) WITHOUT ROWID;

-- Sessions recorded through the raw hook route or imported from a transcript. Holds what
-- the hook input of a later event may not carry (the project the session belongs to) and
-- what `journal_note` over HTTP needs (which token the session came in with, when it was
-- last active).
CREATE TABLE capture_session (
    session_id    TEXT PRIMARY KEY,
    project       TEXT NOT NULL,
    root          TEXT,                  -- project folder on the machine the session ran on
    token_id      INTEGER,               -- api_token.id; NULL for cookie-authenticated calls
    paused        INTEGER NOT NULL DEFAULT 0,
    first_seen_at TEXT NOT NULL,
    last_seen_at  TEXT NOT NULL          -- time of the session's latest recorded event
) WITHOUT ROWID;

CREATE INDEX capture_session_by_token ON capture_session (token_id, last_seen_at);
CREATE INDEX capture_session_by_project ON capture_session (project, last_seen_at);

-- Upload-only tickets handed out by the MCP tool `create_import_ticket`. Only the SHA-256
-- of a ticket is stored. A ticket is accepted by the transcript import endpoint alone.
CREATE TABLE import_ticket (
    ticket_hash TEXT PRIMARY KEY,
    token_id    INTEGER,
    created_at  TEXT NOT NULL,
    expires_at  TEXT NOT NULL
) WITHOUT ROWID;
