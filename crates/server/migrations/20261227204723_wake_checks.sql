-- Wake checks (knowledge/runtime-resources/wake-checks.md): what must hold
-- before a trigger's event or a schedule's fire reaches the agent's model.

-- The check an agent's own schedule carries, copied onto each fire.
ALTER TABLE public.session_schedules
    ADD COLUMN wake_check JSONB;

-- What each check decided, from the session's `wake.checked` event on either
-- plane. Keyed by the message it ran on, so it can arrive before the
-- delivery that sent the message is finished.
CREATE TABLE public.wake_check_results (
    org_id BIGINT NOT NULL REFERENCES public.organizations(org_id),
    input_message_id UUID NOT NULL,
    session_id UUID NOT NULL,
    result JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (org_id, input_message_id)
);

-- A checked event that speaks in a channel conversation waits here, as its
-- rendered message, until its check decided; then it is posted or dropped.
ALTER TABLE public.agent_trigger_deliveries
    ADD COLUMN hand_off_text TEXT,
    ADD COLUMN hand_off_claimed_at TIMESTAMPTZ;

CREATE INDEX idx_agent_trigger_deliveries_hand_off
    ON public.agent_trigger_deliveries (created_at)
    WHERE hand_off_text IS NOT NULL;
