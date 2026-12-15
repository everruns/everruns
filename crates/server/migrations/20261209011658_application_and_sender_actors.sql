-- Applications and GitHub senders as identities
-- (knowledge/runtime-resources/virtual-users.md, "Who speaks").
--
-- 1. Every agent key is an application with its own identity (usage
--    `application`), created with the key and archived when it is revoked.
--    A turn a key starts without an end user is spoken by that identity.
--    An application is not a person: tools that act as the person
--    (`actsAs: user`) still find no one, exactly as before.
-- 2. A GitHub trigger delivery records which person on GitHub caused it
--    (an end-user identity keyed by provider `github`, realm = GitHub host,
--    subject = numeric user id) and their `author_association` with the
--    repository.

ALTER TABLE virtual_users DROP CONSTRAINT virtual_users_usage_check;
ALTER TABLE virtual_users ADD CONSTRAINT virtual_users_usage_check
    CHECK (usage IN ('end_user', 'service', 'organization', 'application'));

-- 1. Agent keys.
ALTER TABLE agent_keys ADD COLUMN virtual_user_id uuid;

CREATE TEMP TABLE agent_key_identity_backfill ON COMMIT DROP AS
SELECT id AS key_id, uuidv7() AS identity_id FROM agent_keys;

INSERT INTO virtual_users (id, org_id, name, description, usage, status, archived_at)
SELECT b.identity_id, k.org_id, k.name, 'Application for agent key ' || k.token_prefix,
       'application',
       CASE WHEN k.revoked_at IS NULL THEN 'active' ELSE 'archived' END,
       k.revoked_at
FROM agent_key_identity_backfill b JOIN agent_keys k ON k.id = b.key_id;

UPDATE agent_keys k SET virtual_user_id = b.identity_id
FROM agent_key_identity_backfill b WHERE b.key_id = k.id;

ALTER TABLE agent_keys
    ADD CONSTRAINT agent_keys_application_fk FOREIGN KEY (org_id, virtual_user_id)
        REFERENCES virtual_users (org_id, id) ON DELETE RESTRICT;
CREATE UNIQUE INDEX agent_keys_virtual_user_unique ON agent_keys (virtual_user_id)
    WHERE virtual_user_id IS NOT NULL;

CREATE FUNCTION create_agent_key_application() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.virtual_user_id IS NULL THEN
        NEW.virtual_user_id := uuidv7();
        INSERT INTO virtual_users (id, org_id, name, description, usage)
        VALUES (NEW.virtual_user_id, NEW.org_id, NEW.name,
                'Application for agent key ' || NEW.token_prefix, 'application');
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER agent_key_application_create BEFORE INSERT ON agent_keys
    FOR EACH ROW EXECUTE FUNCTION create_agent_key_application();

-- The application follows its key: renamed with it, archived when revoked.
CREATE FUNCTION mirror_agent_key_application() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    v_status text := CASE WHEN NEW.revoked_at IS NULL THEN 'active' ELSE 'archived' END;
BEGIN
    IF NEW.virtual_user_id IS NULL THEN
        RETURN NEW;
    END IF;
    UPDATE virtual_users
    SET name = NEW.name,
        status = v_status,
        archived_at = CASE WHEN v_status = 'active' THEN NULL ELSE COALESCE(archived_at, NEW.revoked_at) END
    WHERE id = NEW.virtual_user_id AND usage = 'application'
      AND (name IS DISTINCT FROM NEW.name OR status IS DISTINCT FROM v_status);
    UPDATE principals
    SET status = v_status,
        archived_at = CASE WHEN v_status = 'active' THEN NULL ELSE COALESCE(archived_at, NEW.revoked_at) END,
        updated_at = now()
    WHERE org_id = NEW.org_id AND kind = 'virtual_user' AND subject_id = NEW.virtual_user_id
      AND status IS DISTINCT FROM v_status;
    RETURN NEW;
END $$;
CREATE TRIGGER agent_key_application_status AFTER UPDATE OF name, revoked_at ON agent_keys
    FOR EACH ROW EXECUTE FUNCTION mirror_agent_key_application();

-- 2. GitHub trigger deliveries.
ALTER TABLE agent_trigger_deliveries
    ADD COLUMN sender_virtual_user_id uuid,
    ADD COLUMN sender_association text,
    ADD CONSTRAINT agent_trigger_deliveries_sender_fk FOREIGN KEY (org_id, sender_virtual_user_id)
        REFERENCES virtual_users (org_id, id) ON DELETE SET NULL (sender_virtual_user_id);
