-- The owner's own icons: a name to type after ":" and the stored image shown for it.
CREATE TABLE icon (
    name       TEXT PRIMARY KEY,
    file_id    TEXT NOT NULL REFERENCES file(id),
    created_at TEXT NOT NULL
) WITHOUT ROWID;
