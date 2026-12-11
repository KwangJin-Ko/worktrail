-- Tags the fold has already put on a session entry (JSON array of tag names).
-- The fold adds a narrative tag to an entry only when it is not listed here, so a tag the
-- owner renamed, merged into another one or took off the entry does not come back at the
-- next event of that session or at `kjko-workspace reindex`.
ALTER TABLE item ADD COLUMN rendered_tags TEXT;

-- Entries that exist already: every tag a narrative of their session ever named counts as
-- already added (they were all attached by the fold before this column existed).
UPDATE item
SET rendered_tags = (
    SELECT json_group_array(name)
    FROM (
        SELECT DISTINCT trim(ltrim(trim(j.value), '#')) AS name
        FROM session_event e,
             json_each(CASE WHEN json_valid(e.payload) THEN e.payload ELSE '{}' END, '$.tags') j
        WHERE e.session_id = substr(item.source_ref, 1, instr(item.source_ref, '#') - 1)
          AND e.kind = 'narrative'
          AND j.type = 'text'
    )
)
WHERE source = 'claude_code'
  AND source_ref IS NOT NULL
  AND instr(source_ref, '#') > 1;
