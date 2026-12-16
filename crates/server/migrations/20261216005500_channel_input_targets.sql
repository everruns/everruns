-- Where the answer to each channel input goes, recorded when the input
-- arrives (signed ingress), so a post resolves its reply target with one
-- indexed read instead of searching the session's history. A long-lived
-- per-channel session holds tens of thousands of events; the lookups that
-- searched them ran past their deadline and every post failed.
CREATE TABLE channel_input_targets (
    session_id uuid NOT NULL,
    input_message_id text NOT NULL,
    -- The agent channel the input arrived on (its ingress).
    channel_id uuid NOT NULL,
    -- The platform's key for the input (a Slack `channel:ts`), when it has one.
    message_key text,
    -- The thread the answer goes to; empty for a top-level post.
    thread_ref text NOT NULL,
    -- The whole delivery target (platform channel, thread, extras).
    target jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (session_id, input_message_id)
);

-- A session's inputs on a channel, newest first.
CREATE INDEX idx_channel_input_targets_recent
    ON channel_input_targets (session_id, channel_id, created_at DESC);
