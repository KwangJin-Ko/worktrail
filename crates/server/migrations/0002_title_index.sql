-- Exact-title lookups: resolving `[[Title]]` references on every body save and
-- `GET /api/v1/items?title=`. Without it each lookup scans the whole item table.
CREATE INDEX item_title ON item (title) WHERE deleted_at IS NULL;
