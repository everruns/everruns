-- Stuck agents (knowledge/runtime-resources/stuck-agents.md): which runs wait
-- for a person, stopped or went silent, and the Slack message that says so.

-- What the latest turn of a watched session is doing, from its turn events on
-- either plane. A session on a data plane reports its status only when a turn
-- ends, so this is where the control plane reads that one waits or runs.
CREATE TABLE public.session_turn_watch (
    session_id UUID PRIMARY KEY,
    org_id BIGINT NOT NULL REFERENCES public.organizations(org_id),
    turn_id TEXT,
    -- The message the turn runs for.
    input_message_id TEXT,
    state TEXT NOT NULL CHECK (state IN ('running', 'waiting', 'stopped', 'ended')),
    -- The event that set the state. An older one never replaces it.
    sequence INTEGER NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    changed_at TIMESTAMPTZ NOT NULL,
    -- Why it stopped: {"code": ..., "fields": {...}}.
    error JSONB,
    -- When to look at it again; NULL once there is nothing left to look for.
    check_at TIMESTAMPTZ
);

CREATE INDEX idx_session_turn_watch_check
    ON public.session_turn_watch (check_at)
    WHERE check_at IS NOT NULL;

-- One Slack message per problem. The row is written before the message is
-- sent, so a crash in between can lose a notice but never repeat one.
CREATE TABLE public.stuck_agent_notices (
    id UUID PRIMARY KEY DEFAULT public.uuidv7(),
    org_id BIGINT NOT NULL REFERENCES public.organizations(org_id),
    session_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('permission', 'stopped', 'silent')),
    -- The request, the turn, or the last event before the silence.
    problem_key TEXT NOT NULL,
    -- The agent channel it was posted through, and where in Slack.
    channel_id UUID NOT NULL,
    slack_channel TEXT NOT NULL,
    thread_ts TEXT NOT NULL DEFAULT '',
    message_ts TEXT,
    title TEXT NOT NULL,
    agent_name TEXT NOT NULL,
    -- The Slack user the work is for.
    requester TEXT,
    -- The session event the problem was read from.
    sequence INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'posting'
        CHECK (state IN ('posting', 'retry', 'open', 'resolved', 'failed')),
    outcome TEXT,
    check_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    resolved_at TIMESTAMPTZ,
    UNIQUE (session_id, kind, problem_key)
);

CREATE INDEX idx_stuck_agent_notices_open
    ON public.stuck_agent_notices (check_at)
    WHERE state = 'open';
