-- Session schedules on data plane v2 (2026-12-09): the session's shard is
-- its only schedule store.
--
-- dp_channel_delivery: v2 sessions bound to a Slack conversation that the
-- control plane told their shard about (`Op::ChannelDelivery`). Their
-- schedules' fires come back on the feed instead of being admitted on the
-- shard, so the control plane posts the turn's replies.
CREATE TABLE dp_channel_delivery (
    session_id TEXT PRIMARY KEY,
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- dp_schedule_fires: those fires, from the feed (`Record::ScheduleFire`),
-- until the control plane admitted each through the channel host. Kept
-- after sending, as the record of what was sent.
CREATE TABLE dp_schedule_fires (
    message_id TEXT PRIMARY KEY,
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    schedule_id TEXT NOT NULL,
    text TEXT NOT NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    claimed_at TIMESTAMPTZ,
    attempts INT NOT NULL DEFAULT 0,
    sent_at TIMESTAMPTZ,
    -- 'channel' (posted through the channel host) or 'session' (admitted
    -- without a live channel to post in).
    sent_via TEXT
);

CREATE INDEX dp_schedule_fires_unsent ON dp_schedule_fires (created_at)
    WHERE sent_at IS NULL;
