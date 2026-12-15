-- Limits on event triggers (knowledge/operations/background-limits.md,
-- "Event triggers"): deliveries can now be skipped (a budget or the hourly
-- ceiling) or coalesced (a CI result for a subject that ran within the
-- cooldown), and every
-- event trigger gets a daily budget created on its first event.

ALTER TABLE public.agent_trigger_deliveries
    DROP CONSTRAINT agent_trigger_deliveries_status_check;
ALTER TABLE public.agent_trigger_deliveries
    ADD CONSTRAINT agent_trigger_deliveries_status_check CHECK (
        status::text = ANY (ARRAY[
            'dispatched'::text, 'filtered'::text, 'duplicate'::text, 'failed'::text,
            'skipped'::text, 'coalesced'::text
        ])
    );

-- Recent dispatches per trigger and subject: the hourly ceiling and the
-- per-subject cooldown read these on every event.
CREATE INDEX agent_trigger_deliveries_recent_idx
    ON public.agent_trigger_deliveries (trigger_id, status, created_at DESC);

-- One automatic daily budget per trigger; concurrent first events converge on
-- one row. Budgets people create on a trigger are not covered.
CREATE UNIQUE INDEX budgets_event_trigger_default_unique
    ON public.budgets (org_id, subject_id)
    WHERE subject_type = 'agent_trigger'
      AND status <> 'disabled'
      AND metadata->>'created_by' = 'background_limits';
