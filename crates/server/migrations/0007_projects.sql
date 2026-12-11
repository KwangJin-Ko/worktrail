-- Project view: renaming and merging projects.
--
-- A project is a name (the folder name of the project root). When the owner renames one,
-- or merges two folders that are the same project, sessions that still report the old
-- name must land on the new one: the alias is applied when a session is folded and when
-- the capture policy looks a project up.
CREATE TABLE project_alias (
    old_name   TEXT PRIMARY KEY,
    new_name   TEXT NOT NULL,
    created_at TEXT NOT NULL
) WITHOUT ROWID;

-- Per-project aggregates and lists over all kinds (`item_kind_project` starts with kind).
CREATE INDEX item_project ON item (project) WHERE deleted_at IS NULL;
