-- Sample data is recognised by this column, not by the tag `샘플` (a tag is an ordinary word
-- the owner can put on real items). `seed-demo` stamps every row it creates with the row's
-- `updated_at` at the end of seeding; the column cannot be set through the API.
-- `clear-demo` removes only stamped rows, and a stamped row the owner edited afterwards
-- (a `user` revision later than the stamp) is moved to the trash instead of being erased.
ALTER TABLE item ADD COLUMN demo_at TEXT;

CREATE INDEX item_demo ON item (demo_at) WHERE demo_at IS NOT NULL;

-- Sample rows seeded before this column existed.
-- 1. Entries of sample sessions: session ids of the form `<name>-demo-<key>` (a real Claude
--    Code session id is a UUID) that also carry the sample tag.
UPDATE item
SET demo_at = updated_at
WHERE source = 'claude_code'
  AND source_ref IS NOT NULL
  AND instr(source_ref, '#') > 1
  AND instr(substr(source_ref, 1, instr(source_ref, '#') - 1), '-demo-') > 0
  AND EXISTS (
      SELECT 1 FROM item_tag it JOIN tag t ON t.id = it.tag_id
      WHERE it.item_pk = item.pk AND t.name = '샘플'
  );

-- 2. Sample pages, tasks, blocks and notes: tagged `샘플`, never ingested, and created in
--    the same seed run as a sample session entry (one transaction, so within seconds of it).
--    An item the owner tagged `샘플` at any other time is not touched.
UPDATE item
SET demo_at = created_at
WHERE demo_at IS NULL
  AND source = 'manual'
  AND EXISTS (
      SELECT 1 FROM item_tag it JOIN tag t ON t.id = it.tag_id
      WHERE it.item_pk = item.pk AND t.name = '샘플'
  )
  AND EXISTS (
      SELECT 1 FROM item e
      WHERE e.demo_at IS NOT NULL
        AND e.source = 'claude_code'
        AND abs(julianday(e.created_at) - julianday(item.created_at)) * 86400.0 < 120.0
  );
