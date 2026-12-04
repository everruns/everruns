-- Observation time is not the provider's actual stop time. Keep the recorded
-- bounds, but do not price an interval closed by a late observation or move.
CREATE FUNCTION public.sandbox_runtime_unverified(
    p_org bigint, p_sandbox uuid, p_generation bigint, p_end timestamptz
) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.sandbox_events e
        WHERE e.org_id = p_org AND e.sandbox_id = p_sandbox AND e.generation = p_generation
          AND e.at >= p_end AND e.at < p_end + interval '5 minutes'
          AND e.action = 'pause' AND e.outcome = 'done'
          AND NOT EXISTS (
              SELECT 1 FROM public.sandbox_state_transitions n
              WHERE n.org_id = p_org AND n.sandbox_id = p_sandbox
                AND n.at > p_end AND n.at <= e.at AND n.state <> 'ready'
          )
          AND ((e.actor = 'provider' AND e.reason IN ('provider_missing', 'provider_stopped'))
               OR (e.actor = 'move' AND e.reason = 'moved'))
    )
$$;

-- Select original postings by their indexed posting window, then include ALL
-- corrections for those records. A later correction must not disappear when a
-- user opens an earlier period. Every caller supplies its authorized org.
CREATE FUNCTION public.usage_cost_facts(p_org bigint, p_from timestamptz, p_to timestamptz, p_kind text DEFAULT NULL, p_sessions uuid[] DEFAULT NULL, p_agent uuid DEFAULT NULL)
RETURNS TABLE(journal_id uuid, at timestamptz, basis text, amount double precision, unpriced boolean,
    session_id uuid, agent_id uuid, user_id uuid)
LANGUAGE sql STABLE AS $$
    SELECT first.journal_id, first.created_at,
        CASE WHEN bool_or(l.meter_source = 'cost_host') THEN 'host'
             WHEN bool_or(l.meter_source = 'cost_invalidated') THEN 'unpriced'
             ELSE COALESCE(MAX(l.basis), 'unpriced') END,
        CASE WHEN bool_or(l.meter_source = 'cost_invalidated')
                  AND NOT bool_or(l.meter_source = 'cost_host') THEN NULL
             ELSE SUM(l.amount) FILTER (WHERE l.basis IS DISTINCT FROM 'unpriced') END,
        NOT bool_or(l.meter_source = 'cost_host') AND (
            bool_or(l.meter_source = 'cost_invalidated' OR l.basis IS NULL OR l.basis = 'unpriced')
            OR bool_or(CASE WHEN jsonb_typeof(source.metadata->'cost_unknown_components') = 'array'
                THEN jsonb_array_length(source.metadata->'cost_unknown_components') > 0 ELSE false END)
        ),
        COALESCE(first.session_id, source.session_id),
        COALESCE(first.agent_id, source.agent_id),
        COALESCE(first.user_id, source.user_id)
    FROM public.usage_ledger first
    JOIN public.usage_journal source ON source.id = first.journal_id AND source.org_id = first.org_id
    JOIN public.usage_ledger l ON l.journal_id = first.journal_id AND l.org_id = first.org_id
        AND l.budget_id IS NULL AND l.currency = 'usd'
    WHERE first.org_id = p_org AND first.budget_id IS NULL AND first.currency = 'usd'
      AND first.meter_source = 'cost' AND first.created_at >= p_from AND first.created_at < p_to
      AND (p_kind IS NULL OR source.kind = p_kind)
      AND (p_agent IS NULL OR first.agent_id = p_agent
          OR (first.agent_id IS NULL AND source.agent_id = p_agent))
      AND (p_sessions IS NULL OR first.session_id = ANY(p_sessions)
          OR (first.session_id IS NULL AND source.session_id = ANY(p_sessions)))
    GROUP BY first.journal_id, first.created_at, first.session_id, first.agent_id, first.user_id,
        source.session_id, source.agent_id, source.user_id
$$;

CREATE INDEX idx_usage_journal_sandbox_reconciliation
    ON public.usage_journal (created_at, id) WHERE source_type = 'sandbox_span';

-- Append-only repair, also usable by the meter if a lifecycle cause arrives
-- after its cost posting. Never modify an original estimate or a host invoice.
-- Budget windows and manual paused/disabled states remain intact.
CREATE FUNCTION public.reconcile_sandbox_runtime_estimates(
    p_since timestamptz DEFAULT '-infinity', p_limit integer DEFAULT 500
) RETURNS integer LANGUAGE plpgsql AS $$
DECLARE
    span record;
    debit record;
    policy public.budgets%ROWTYPE;
    inserted uuid;
    restored double precision;
    stop_percent double precision;
    repaired integer := 0;
BEGIN
    FOR span IN
        SELECT j.id, j.org_id, j.session_id, j.user_id, j.principal_id, j.agent_id, j.harness_id, c.amount, c.basis
        FROM public.usage_journal j
        JOIN public.usage_ledger c ON c.journal_id = j.id AND c.org_id = j.org_id
            AND c.budget_id IS NULL AND c.meter_source = 'cost' AND c.currency = 'usd'
        JOIN public.sandbox_state_transitions tr ON tr.id::text = j.source_id AND tr.org_id = j.org_id
        CROSS JOIN LATERAL (
            SELECT n.at FROM public.sandbox_state_transitions n
            WHERE n.sandbox_id = tr.sandbox_id AND n.org_id = tr.org_id
              AND (n.at, n.id) > (tr.at, tr.id)
            ORDER BY n.at, n.id LIMIT 1
        ) closing
        WHERE j.source_type = 'sandbox_span' AND j.created_at >= p_since
          AND c.basis IN ('rate', 'list_price')
          AND public.sandbox_runtime_unverified(tr.org_id, tr.sandbox_id, tr.generation, closing.at)
          AND NOT EXISTS (SELECT 1 FROM public.usage_ledger l WHERE l.journal_id = j.id
              AND l.budget_id IS NULL AND l.meter_source IN ('cost_host', 'cost_invalidated'))
        ORDER BY j.created_at, j.id LIMIT p_limit
    LOOP
        INSERT INTO public.usage_ledger (journal_id, org_id, session_id, user_id, principal_id, agent_id, harness_id, currency, amount, meter_source, basis,
            ref_type, ref_id, description, rating_metadata)
        VALUES (span.id, span.org_id, span.session_id, span.user_id, span.principal_id, span.agent_id, span.harness_id, 'usd', -span.amount, 'cost_invalidated', span.basis,
            'sandbox_reconciliation', span.id, 'Estimate withdrawn: historical sandbox runtime is unverified',
            '{"reason":"runtime_unverified"}')
        ON CONFLICT DO NOTHING RETURNING id INTO inserted;
        IF inserted IS NULL THEN CONTINUE; END IF;
        repaired := repaired + 1;

        FOR debit IN
            SELECT l.budget_id, SUM(l.amount) AS amount, MIN(l.created_at) AS posted_at
            FROM public.usage_ledger l
            WHERE l.journal_id = span.id AND l.org_id = span.org_id
              AND l.budget_id IS NOT NULL AND l.currency = 'usd'
              AND l.meter_source <> 'sandbox_reconciliation'
            GROUP BY l.budget_id ORDER BY l.budget_id
        LOOP
            SELECT * INTO policy FROM public.budgets b
            WHERE b.id = debit.budget_id AND b.org_id = span.org_id FOR UPDATE;
            IF NOT FOUND THEN CONTINUE; END IF;
            INSERT INTO public.usage_ledger (journal_id, budget_id, org_id, session_id, user_id, principal_id, agent_id, harness_id, currency, amount,
                meter_source, basis, ref_type, ref_id, description, rating_metadata)
            VALUES (span.id, policy.id, span.org_id, span.session_id, span.user_id, span.principal_id, span.agent_id, span.harness_id, 'usd', -debit.amount,
                'sandbox_reconciliation', 'unpriced', 'sandbox_reconciliation', span.id,
                'Budget debit reversed: historical sandbox runtime is unverified',
                '{"reason":"runtime_unverified"}')
            ON CONFLICT DO NOTHING RETURNING id INTO inserted;
            IF inserted IS NULL OR (policy.period_started_at IS NOT NULL
                AND debit.posted_at < policy.period_started_at) THEN CONTINUE; END IF;

            restored := policy.balance + debit.amount;
            SELECT MIN((step->>'at_percent')::float8) INTO stop_percent
            FROM jsonb_array_elements(COALESCE(policy.policy->'steps', '[]')) step
            WHERE step->>'action' = 'stop';
            stop_percent := COALESCE(stop_percent, 100);
            UPDATE public.budgets SET balance = restored, updated_at = now(),
                status = CASE WHEN status = 'exhausted' AND restored > 0
                    AND "limit" - restored < "limit" * stop_percent / 100 THEN 'active' ELSE status END
            WHERE id = policy.id AND org_id = span.org_id;
        END LOOP;
    END LOOP;
    RETURN repaired;
END
$$;

-- Bound each repair statement, but repair all known historical cases before
-- starting the new meter. Reapplying the repair is harmless.
DO $$ BEGIN
    WHILE public.reconcile_sandbox_runtime_estimates() > 0 LOOP END LOOP;
END $$;
