-- dreaming_work_failure_backoff
-- Consecutive failed maintenance passes of a data-plane session. The
-- external Dreaming owner backs off exponentially on this count, so a
-- session that keeps failing (missing destination, inconsistent retained
-- state, a session gone from its plane) stops being retried every minute.
ALTER TABLE dp_dreaming_work ADD COLUMN failures INTEGER NOT NULL DEFAULT 0;
