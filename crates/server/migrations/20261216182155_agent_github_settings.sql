-- agent_github_settings
-- How an agent's GitHub identity behaves when another agent starts it as a
-- helper (knowledge/integrations/github-model.md, D9). No row means the
-- default, `inherit`: the helper acts through the starting agent's own App.
CREATE TABLE agent_github_settings (
    agent_id uuid PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    org_id bigint NOT NULL,
    as_helper text NOT NULL DEFAULT 'inherit' CHECK (as_helper IN ('inherit', 'own')),
    updated_at timestamptz NOT NULL DEFAULT now()
);
