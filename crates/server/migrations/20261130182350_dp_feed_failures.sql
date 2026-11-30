-- Feed records the control plane could not store (data_plane/feed.rs).
--
-- A record that keeps failing would hold up every record behind it on its
-- shard's feed. After repeated failures over several minutes it is parked
-- here and the feed moves past it. Rows are kept: they are the record of
-- what the control plane never stored. No payload is kept, since a record
-- can carry a task's webhook signing key; the error and the record's kind
-- and session say what was lost, and the shard's session log keeps the rest.
CREATE TABLE dp_feed_failures (
    source TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    record_index BIGINT NOT NULL,
    record_ordinal BIGINT NOT NULL,
    org_id BIGINT,
    kind TEXT NOT NULL,
    session_id TEXT,
    error TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 1,
    first_failed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_failed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    parked_at TIMESTAMPTZ,
    PRIMARY KEY (source, incarnation, record_index, record_ordinal)
);

CREATE INDEX dp_feed_failures_parked ON dp_feed_failures (parked_at)
    WHERE parked_at IS NOT NULL;
