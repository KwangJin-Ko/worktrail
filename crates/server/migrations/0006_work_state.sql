-- Progress state for the status board ("칸반"): where a piece of work stands, for any kind
-- of item, apart from tags and apart from `status` (which for a journal entry means
-- live/final/trivial). NULL = not on the board.
--   work_state     'todo' | 'doing' | 'done' | 'cancelled' | NULL
--   work_state_at  when work_state last changed (RFC 3339, UTC)
-- A task's work_state always equals its status; the server keeps the two in step. The
-- session fold neither reads nor writes these columns.
ALTER TABLE item ADD COLUMN work_state TEXT;
ALTER TABLE item ADD COLUMN work_state_at TEXT;

-- Tasks that exist already: their status is their state. When it last changed is not
-- recorded, so the last change of the task stands in for it.
UPDATE item
SET work_state = status,
    work_state_at = updated_at
WHERE kind = 'task'
  AND status IN ('todo', 'doing', 'done', 'cancelled');

CREATE INDEX item_work_state ON item (work_state, sort_key) WHERE work_state IS NOT NULL AND deleted_at IS NULL;
