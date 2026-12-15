-- Principal cleanup (agent identity redesign, decision 9).
--
-- 1. The per-org `system` principal becomes the `organization` principal. It
--    was one row per org already (subject = org id), shared under two names
--    (`system-owner`, `external-users`).
-- 2. Identities that are not people (agent, organization and application
--    identities: every actor whose usage is not `end_user`) always hang off
--    the organization principal. Before, a hand-made service identity was
--    parented to the admin who created it, so the lineage resolved every
--    unattended run to that admin.
-- 3. Who created an identity moves to `actors.created_by_user_id`, recorded
--    from the old lineage before it is cut.
--
-- Rows are updated in place; nothing is deleted. Sessions, schedules and
-- channels keep the owner they snapshotted when they were created.

ALTER TABLE principals DROP CONSTRAINT principals_kind_check;
UPDATE principals SET kind = 'organization' WHERE kind = 'system';
ALTER TABLE principals ADD CONSTRAINT principals_kind_check
    CHECK (kind = ANY (ARRAY['user'::text, 'actor'::text, 'organization'::text]));

ALTER TABLE actors ADD COLUMN created_by_user_id uuid REFERENCES users(id);

UPDATE actors a
SET created_by_user_id = p.resolved_user_id
FROM principals p
WHERE p.kind = 'actor'
  AND p.org_id = a.org_id
  AND p.subject_id = a.id
  AND a.usage <> 'end_user'
  AND p.resolved_user_id IS NOT NULL
  AND EXISTS (SELECT 1 FROM users u WHERE u.id = p.resolved_user_id);

-- Every org with a non-person identity principal gets its organization
-- principal (the row the server would create on first use).
INSERT INTO principals (id, public_id, org_id, kind, subject_id, metadata, status)
SELECT n.id, 'principal_' || replace(n.id::text, '-', ''), n.org_id, 'organization',
       lpad(to_hex(n.org_id), 32, '0')::uuid,
       '{"name": "organization", "source": "organization"}'::jsonb, 'active'
FROM (
    SELECT DISTINCT p.org_id, uuidv7() AS id
    FROM principals p
    JOIN actors a ON a.id = p.subject_id AND a.org_id = p.org_id
    WHERE p.kind = 'actor' AND a.usage <> 'end_user'
) n
ON CONFLICT (org_id, kind, subject_id) DO NOTHING;

UPDATE principals p
SET parent_principal_id = o.id,
    resolved_user_id = NULL
FROM actors a, principals o
WHERE p.kind = 'actor'
  AND a.id = p.subject_id
  AND a.org_id = p.org_id
  AND a.usage <> 'end_user'
  AND o.org_id = p.org_id
  AND o.kind = 'organization'
  AND o.subject_id = lpad(to_hex(p.org_id), 32, '0')::uuid
  AND (p.parent_principal_id IS DISTINCT FROM o.id OR p.resolved_user_id IS NOT NULL);
