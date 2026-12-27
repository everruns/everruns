-- agent_helper_connections
-- How an agent uses each kind of connection when another agent starts it as
-- a helper (a subagent or thread): `inherit` acts through the starting
-- agent's connection, `own` through this agent's own
-- (knowledge/integrations/helper-connections.md). No row means the kind's
-- default: `inherit` for github and mcp, `own` for slack.
-- Replaces agent_github_settings, whose rows move here as kind 'github'.
CREATE TABLE agent_helper_connections (
    agent_id uuid NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    org_id bigint NOT NULL,
    kind text NOT NULL CHECK (kind IN ('github', 'slack', 'mcp')),
    mode text NOT NULL CHECK (mode IN ('inherit', 'own')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (agent_id, kind)
);

INSERT INTO agent_helper_connections (agent_id, org_id, kind, mode, updated_at)
SELECT agent_id, org_id, 'github', as_helper, updated_at FROM agent_github_settings;

DROP TABLE agent_github_settings;
