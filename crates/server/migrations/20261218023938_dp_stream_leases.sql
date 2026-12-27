-- Which control plane instance reads each data plane shard's stream
-- (agentd `/v1/stream?shard=N`). One reader per (plane, shard) at a time;
-- a lease lapses when its holder stops renewing it, and another takes it.
-- The read position itself is dp_feed_sources (the feed's stored cursor),
-- which every enqueue advances under its row lock, so a reader that lost
-- its lease mid-read only repeats records the inbox already skips.
CREATE TABLE dp_stream_leases (
    data_plane_id TEXT NOT NULL,
    shard TEXT NOT NULL,
    holder TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (data_plane_id, shard)
);

-- An org whose usage policies allow no more spend has its namespace closed
-- (`data_plane::spend_gate`), apart from an operator's suspension (`state`):
-- the namespace is open only when the org is active and not spend-closed.
ALTER TABLE dp_orgs ADD COLUMN spend_closed BOOLEAN NOT NULL DEFAULT false;
