-- Running time of data-plane sandboxes, from the leases their shard mirrors.
--
-- A data-plane session's `sandboxes` row never changes state (its shard owns
-- the box), so `sandbox_state_transitions` says nothing about when it ran and
-- its time was neither shown nor priced. Each box is one leased resource whose
-- metadata carries the shard's own clock (`shard`, written by the feed mirror
-- since this migration; older leases have none and stay out, because their
-- stored times are when the mirror last changed, not when the box was used).
--
-- A run ends at its release, or one lease length after its last use when the
-- release came later than that: a release found late (a move, a baseline
-- reset, a failed cleanup) is not proof the provider kept the box running.
CREATE VIEW public.sandbox_lease_runs AS
SELECT l.id AS lease_id, s.id AS sandbox_id, s.org_id, s.generation, l.status,
       (l.metadata->'shard'->>'started_at')::timestamptz AS started_at,
       LEAST(CASE WHEN l.status = 'released' THEN l.cleanup_completed_at END,
             (l.metadata->'shard'->>'last_used_at')::timestamptz
                 + make_interval(secs => l.lease_duration_seconds)) AS ended_at
FROM public.leased_resources l
JOIN public.sandboxes s ON s.session_id = l.session_id AND s.org_id = l.org_id
    AND s.provider = l.provider AND s.role = 'primary'
WHERE l.resource_type = 'sandbox' AND l.metadata ? 'shard';

CREATE INDEX idx_leased_resources_shard_sandboxes
    ON public.leased_resources (session_id)
    WHERE resource_type = 'sandbox' AND metadata ? 'shard';

-- State changes of every sandbox, whichever plane runs it. Runs that touch
-- (a box replaced while its predecessor is still being deleted) merge, so
-- each closed run is one `ready` followed by one `absent`.
-- Partitioned by org and sandbox so either filter reaches the leases.
CREATE VIEW public.sandbox_lifecycle AS
SELECT id, sandbox_id, org_id, generation, state, at FROM public.sandbox_state_transitions
UNION ALL
SELECT 0::bigint, run.sandbox_id, run.org_id, run.generation, change.state, change.at
FROM (
    SELECT org_id, sandbox_id, generation,
           min(started_at) AS started_at, max(ended_at) AS ended_at
    FROM (
        SELECT marked.*, count(*) FILTER (WHERE gap) OVER (
                   PARTITION BY org_id, sandbox_id ORDER BY started_at, lease_id) AS run_no
        FROM (
            SELECT r.*, started_at > max(ended_at) OVER (
                       PARTITION BY org_id, sandbox_id ORDER BY started_at, lease_id
                       ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS gap
            FROM public.sandbox_lease_runs r
            WHERE ended_at > started_at
        ) marked
    ) numbered
    GROUP BY org_id, sandbox_id, generation, run_no
) run
CROSS JOIN LATERAL (VALUES ('ready'::text, run.started_at), ('absent'::text, run.ended_at)) change(state, at)
WHERE change.at <= now();
