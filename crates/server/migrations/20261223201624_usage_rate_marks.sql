-- Spend-rate rules on usage policies (`budgets.policy.rate_rules`).
--
-- One row per (rule, session, window bucket) records that a steer note was
-- given (kind 'steer'), or that the person let the session past a rate ask
-- for that bucket (kind 'approved'). Rows are permanent, like notices and
-- approvals.
CREATE TABLE public.usage_rate_marks (
    budget_id uuid NOT NULL REFERENCES public.budgets(id),
    rule_index smallint NOT NULL,
    session_id uuid NOT NULL,
    bucket_start timestamp with time zone NOT NULL,
    kind text NOT NULL CHECK (kind IN ('steer', 'approved')),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (budget_id, rule_index, session_id, bucket_start, kind)
);

