-- Run with psql -X -v ON_ERROR_STOP=1 on a read replica with visibility
-- across organizations. Counts only. A nonzero count needs investigation.
-- Also reconcile provider inventories before removing cleanup support:
-- untracked machines and external clients cannot be ruled out from SQL.
BEGIN READ ONLY;
SET LOCAL statement_timeout = '30s';
SET LOCAL lock_timeout = '2s';
SET LOCAL row_security = off;
SET LOCAL search_path = pg_catalog, public;

WITH providers(provider) AS (VALUES ('boxd'), ('modal'), ('e2b')),
bindings AS (
    SELECT capability_id, config FROM agent_capabilities
    UNION ALL
    SELECT capability_id, config FROM harness_capabilities
)
SELECT p.provider,
    (SELECT count(*) FROM actor_connections c WHERE c.provider = p.provider) AS connections,
    (SELECT count(*) FROM bindings b WHERE b.capability_id = p.provider
        OR (b.capability_id = 'session_sandbox' AND b.config->>'provider' = p.provider)) AS bindings,
    (SELECT count(*) FROM execution_environments e
        JOIN execution_environment_revisions r ON r.id = e.current_revision_id
        WHERE e.status = 'active' AND r.profile #>> '{target,provider}' = p.provider) AS active_templates,
    (SELECT count(*) FROM sandboxes s WHERE s.provider = p.provider
        AND s.deleted_at IS NULL AND s.observed_state <> 'deleted') AS retained_sandboxes,
    (SELECT count(*) FROM sandboxes s JOIN sandbox_instances i ON i.sandbox_id = s.id
        WHERE s.provider = p.provider AND i.retired_at IS NULL) AS unretired_instances,
    (SELECT count(*) FROM leased_resources l WHERE l.provider = p.provider
        AND l.cleanup_completed_at IS NULL) AS outstanding_leases,
    (SELECT count(*) FROM sandbox_orphan_sightings o WHERE o.provider = p.provider
        AND o.deleted_at IS NULL) AS unresolved_orphans,
    (SELECT count(*) FROM sandboxes s WHERE s.provider = p.provider
        AND greatest(s.created_at, s.last_activity_at) >= now() - interval '90 days') AS recent_sandboxes
FROM providers p ORDER BY p.provider;
ROLLBACK;
