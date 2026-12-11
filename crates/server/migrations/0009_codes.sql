-- Numbers for looking things up and talking about them.
--   Claude Code sessions: CC-<n>, in the order the sessions started. All journal entries of
--   a session carry the same number.
--   Documents: a top-level document is given a prefix by the owner; the documents below it
--   continue it (<prefix>-1, <prefix>-1-2, ...).
-- The number an item shows is stored in its props (`$.code`); this table is where the
-- session numbers are handed out.
CREATE TABLE session_number (
    session_id TEXT PRIMARY KEY,
    n          INTEGER NOT NULL UNIQUE
) WITHOUT ROWID;

INSERT INTO session_number (session_id, n)
SELECT s, ROW_NUMBER() OVER (ORDER BY first_at, s)
FROM (
    SELECT substr(source_ref, 1, instr(source_ref, '#') - 1) AS s,
           MIN(COALESCE(start_at, created_at)) AS first_at
    FROM item
    WHERE kind = 'entry' AND source = 'claude_code' AND instr(source_ref, '#') > 1
    GROUP BY 1
);

UPDATE item
SET props = json_set(
        CASE WHEN json_valid(props) THEN props ELSE '{}' END,
        '$.code',
        'CC-' || (SELECT n FROM session_number WHERE session_id = substr(item.source_ref, 1, instr(item.source_ref, '#') - 1)))
WHERE kind = 'entry' AND source = 'claude_code' AND instr(source_ref, '#') > 1;
