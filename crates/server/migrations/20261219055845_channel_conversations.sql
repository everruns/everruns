-- Conversations of a coordinated channel ("one agent, with threads"): which
-- work threads a platform conversation (a Slack thread, a DM) is linked to,
-- and its latest lines, so every message is routed to the session that
-- should take it. One row per conversation, rewritten whole; the record is
-- bounded (20 lines, 8 linked threads). The coordinator's quiet inbox is the
-- row keyed '@coordinator-inbox'.
CREATE TABLE channel_conversations (
    channel_id uuid NOT NULL REFERENCES agent_channels(id) ON DELETE CASCADE,
    conversation_key text NOT NULL,
    record jsonb NOT NULL,
    -- Session ids of the linked work, for "which conversations does this
    -- thread speak in".
    work_sessions text[] NOT NULL DEFAULT '{}',
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (channel_id, conversation_key)
);

CREATE INDEX idx_channel_conversations_work
    ON channel_conversations USING gin (work_sessions);
