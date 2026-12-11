-- Files put into documents (images, videos, office documents, ...). The bytes live under
-- <data dir>/files/<id>; this row is what is known about them.
CREATE TABLE file (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    size       INTEGER NOT NULL,
    created_at TEXT NOT NULL
) WITHOUT ROWID;
