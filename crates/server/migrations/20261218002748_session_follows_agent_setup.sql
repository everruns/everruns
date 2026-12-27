-- A session follows its agent's harness and sandbox when the agent changes
-- them, unless the session chose its own (owner, 2026-12-18).
--
-- own_setup: true = the session chose its harness or sandbox, false = it
-- took the agent's, NULL = created before this column and not yet judged
-- (the data plane infers it once from the agent's revision the session
-- started on). Added without a default so existing rows stay NULL, then the
-- default applies to new rows only. Both statements are metadata-only.
ALTER TABLE sessions ADD COLUMN own_setup BOOLEAN;
ALTER TABLE sessions ALTER COLUMN own_setup SET DEFAULT false;

-- A primary sandbox the session no longer runs because its agent dropped
-- it. The row stays as history; the session's sandbox lookups skip it.
ALTER TABLE sandboxes ADD COLUMN released_at TIMESTAMPTZ;
