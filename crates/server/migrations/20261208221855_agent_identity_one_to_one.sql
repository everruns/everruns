-- Every agent has exactly one identity, created with it and never shared.
--
-- Until now an agent's service virtual user appeared lazily on its first
-- unattended action, several agents could point at the same one, and an
-- agent's identity could be rebound later. Sharing meant archiving one agent
-- deleted the connections every other agent used, and rebinding made channel
-- and trigger snapshots drift from the agent they belonged to.
--
-- This migration:
-- 1. splits shared identities: the oldest agent keeps the shared one, every
--    other agent gets its own (recorded in agent_identity_splits, so the
--    agents that must reconnect accounts can be listed);
-- 2. backfills an identity for every agent that has none;
-- 3. enforces one agent per identity and an immutable link;
-- 4. creates the identity in the same statement as the agent;
-- 5. mirrors the agent's lifecycle status onto its identity and principal.
--
-- Nothing is deleted: split agents keep their history, and the shared
-- identity's connections stay with the agent that keeps it.

CREATE TABLE agent_identity_splits (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    agent_id UUID NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    previous_virtual_user_id UUID NOT NULL,
    new_virtual_user_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
COMMENT ON TABLE agent_identity_splits IS
  'Agents that shared a service identity before identities became one per agent. The listed agent got its own identity and must reconnect accounts the shared identity held.';

-- 1. Split shared identities.
WITH ranked AS (
    SELECT id, org_id, virtual_user_id,
           row_number() OVER (PARTITION BY virtual_user_id ORDER BY created_at, id) AS rn
    FROM agents
    WHERE virtual_user_id IS NOT NULL
)
INSERT INTO agent_identity_splits (org_id, agent_id, previous_virtual_user_id)
SELECT org_id, id, virtual_user_id FROM ranked WHERE rn > 1;

UPDATE agents a SET virtual_user_id = NULL
FROM agent_identity_splits s
WHERE s.agent_id = a.id;

-- 2. Backfill an identity for every agent without one. The link guard
-- requires an active identity, so identities are created active and then
-- follow the agent's status in step 5's backfill.
CREATE TEMP TABLE agent_identity_backfill ON COMMIT DROP AS
SELECT id AS agent_id, org_id, public_id, name, uuidv7() AS virtual_user_id
FROM agents
WHERE virtual_user_id IS NULL;

INSERT INTO virtual_users (id, org_id, name, description, usage)
SELECT virtual_user_id, org_id, name, 'Identity for agent ' || public_id, 'service'
FROM agent_identity_backfill;

UPDATE agents a SET virtual_user_id = b.virtual_user_id
FROM agent_identity_backfill b
WHERE b.agent_id = a.id;

UPDATE agent_identity_splits s SET new_virtual_user_id = a.virtual_user_id
FROM agents a
WHERE a.id = s.agent_id;

-- 3. One agent per identity; the link never changes once the identity is used.
CREATE UNIQUE INDEX agents_virtual_user_one_to_one
    ON agents (virtual_user_id) WHERE virtual_user_id IS NOT NULL;

CREATE FUNCTION agent_identity_in_use(identity UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM principals WHERE kind = 'virtual_user' AND subject_id = identity)
        OR EXISTS (SELECT 1 FROM virtual_user_connections WHERE virtual_user_id = identity)
        OR EXISTS (SELECT 1 FROM github_apps WHERE virtual_user_id = identity)
        OR EXISTS (SELECT 1 FROM sessions WHERE virtual_user_id = identity)
$$;

-- The one change allowed: an identity nothing has used yet (no principal,
-- connection, GitHub App or session) may be swapped for an existing service
-- account, which is how an agent adopts a hand-made account at creation. The
-- unused identity is soft-deleted, never purged.
CREATE FUNCTION protect_agent_identity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.virtual_user_id IS NULL OR NEW.virtual_user_id IS NOT DISTINCT FROM OLD.virtual_user_id THEN
        RETURN NEW;
    END IF;
    -- The foreign key's ON DELETE SET NULL clears a link whose identity row
    -- was physically removed.
    IF NEW.virtual_user_id IS NULL
       AND NOT EXISTS (SELECT 1 FROM virtual_users WHERE id = OLD.virtual_user_id) THEN
        RETURN NEW;
    END IF;
    IF NEW.virtual_user_id IS NOT NULL AND NOT agent_identity_in_use(OLD.virtual_user_id) THEN
        UPDATE virtual_users
        SET status = 'deleted', archived_at = COALESCE(archived_at, now()), deleted_at = now()
        WHERE id = OLD.virtual_user_id AND usage = 'service';
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'An agent''s identity cannot change once it has been used'
        USING ERRCODE = 'check_violation';
END $$;
CREATE TRIGGER agent_identity_immutable BEFORE UPDATE OF virtual_user_id ON agents
    FOR EACH ROW EXECUTE FUNCTION protect_agent_identity();

-- The link guard checked on every UPDATE that names the column, even when the
-- value is unchanged; with the identity now archived alongside its agent, that
-- would refuse restoring an archived agent. Check only a new link.
CREATE OR REPLACE FUNCTION public.enforce_agent_service_virtual_user() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF NEW.virtual_user_id IS NOT NULL
       AND (TG_OP = 'INSERT' OR NEW.virtual_user_id IS DISTINCT FROM OLD.virtual_user_id)
       AND NOT EXISTS (
        SELECT 1 FROM virtual_users WHERE id=NEW.virtual_user_id AND org_id=NEW.org_id AND usage='service' AND status='active'
    ) THEN
        RAISE EXCEPTION 'Agent requires an active service virtual user in its organization';
    END IF;
    RETURN NEW;
END;
$$;

-- 4. Create the identity with the agent. Named to sort before
-- agent_service_virtual_user_guard, which checks the link it sets.
--
-- Upserts (ON CONFLICT DO UPDATE) also fire BEFORE INSERT triggers, so an
-- identity is only created when no row the insert could conflict with exists;
-- otherwise the conflicting row already has its identity.
CREATE FUNCTION create_agent_identity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.virtual_user_id IS NULL AND NOT EXISTS (
        SELECT 1 FROM agents
        WHERE id = NEW.id
           OR (org_id = NEW.org_id AND public_id = NEW.public_id)
           OR (org_id = NEW.org_id AND name = NEW.name AND status <> 'deleted')
    ) THEN
        NEW.virtual_user_id := uuidv7();
        INSERT INTO virtual_users (id, org_id, name, description, usage)
        VALUES (NEW.virtual_user_id, NEW.org_id, NEW.name,
                'Identity for agent ' || NEW.public_id, 'service');
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER agent_identity_create BEFORE INSERT ON agents
    FOR EACH ROW EXECUTE FUNCTION create_agent_identity();

-- 5. The identity and its principal follow the agent's lifecycle, so an
-- archived agent's identity cannot own new work and a restored one can.
CREATE FUNCTION mirror_agent_identity_status() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.virtual_user_id IS NULL THEN
        RETURN NEW;
    END IF;
    UPDATE virtual_users
    SET status = NEW.status,
        archived_at = CASE WHEN NEW.status = 'active' THEN NULL ELSE COALESCE(archived_at, now()) END,
        deleted_at = CASE WHEN NEW.status = 'deleted' THEN COALESCE(deleted_at, now()) ELSE NULL END
    WHERE id = NEW.virtual_user_id AND usage = 'service' AND status IS DISTINCT FROM NEW.status;
    UPDATE principals
    SET status = NEW.status,
        archived_at = CASE WHEN NEW.status = 'active' THEN NULL ELSE COALESCE(archived_at, now()) END,
        deleted_at = CASE WHEN NEW.status = 'deleted' THEN COALESCE(deleted_at, now()) ELSE NULL END,
        updated_at = now()
    WHERE org_id = NEW.org_id AND kind = 'virtual_user' AND subject_id = NEW.virtual_user_id
      AND status IS DISTINCT FROM NEW.status;
    RETURN NEW;
END $$;
CREATE TRIGGER agent_identity_status AFTER INSERT OR UPDATE OF status, virtual_user_id ON agents
    FOR EACH ROW EXECUTE FUNCTION mirror_agent_identity_status();

UPDATE virtual_users v
SET status = a.status,
    archived_at = CASE WHEN a.status = 'active' THEN NULL ELSE COALESCE(v.archived_at, a.archived_at, now()) END,
    deleted_at = CASE WHEN a.status = 'deleted' THEN COALESCE(v.deleted_at, a.deleted_at, now()) ELSE NULL END
FROM agents a
WHERE a.virtual_user_id = v.id AND v.usage = 'service' AND v.status IS DISTINCT FROM a.status;

UPDATE principals p
SET status = a.status,
    archived_at = CASE WHEN a.status = 'active' THEN NULL ELSE COALESCE(p.archived_at, a.archived_at, now()) END,
    deleted_at = CASE WHEN a.status = 'deleted' THEN COALESCE(p.deleted_at, a.deleted_at, now()) ELSE NULL END,
    updated_at = now()
FROM agents a
WHERE p.org_id = a.org_id AND p.kind = 'virtual_user' AND p.subject_id = a.virtual_user_id
  AND p.status IS DISTINCT FROM a.status;
