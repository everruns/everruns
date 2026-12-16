-- runtime_refresh_failure_backoff
-- Consecutive failed runtime definition refreshes of a data-plane session.
-- The refresher backs off exponentially on this count (1 minute doubling to
-- 6 hours) instead of retrying a session that keeps failing every minute.
ALTER TABLE dp_runtime_refresh ADD COLUMN failures INTEGER NOT NULL DEFAULT 0;
