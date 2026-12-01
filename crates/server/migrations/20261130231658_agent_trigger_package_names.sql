-- A trigger's name in its agent's package. Source sync matches triggers by
-- this name; NULL means the trigger was never part of a package.
ALTER TABLE agent_triggers ADD COLUMN package_name TEXT;

CREATE UNIQUE INDEX agent_triggers_package_name_idx
    ON agent_triggers (agent_id, package_name)
    WHERE package_name IS NOT NULL AND archived_at IS NULL AND deleted_at IS NULL;
