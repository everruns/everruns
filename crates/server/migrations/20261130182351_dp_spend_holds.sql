-- Sessions on a data plane held for their own budgets
-- (data_plane/spend_holds.rs).
--
-- A session's own budgets (its, its agent's, its person's...) are shared
-- with other sessions, so only the control plane can say when they stop
-- one. It holds the session on its shard and keeps the hold here, to
-- release it when a budget changes. Rows are kept: a release sets
-- released_at, and a later hold sets it back to NULL.
CREATE TABLE dp_spend_holds (
    session_id TEXT PRIMARY KEY,
    org_id BIGINT NOT NULL,
    reading JSONB NOT NULL,
    held_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    released_at TIMESTAMPTZ
);

CREATE INDEX dp_spend_holds_active ON dp_spend_holds (org_id)
    WHERE released_at IS NULL;
