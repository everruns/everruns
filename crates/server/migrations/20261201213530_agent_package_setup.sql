-- agent_package_setup
CREATE TABLE agent_package_setups (
    agent_id UUID PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    template JSONB NOT NULL,
    template_digest TEXT NOT NULL,
    answers JSONB NOT NULL DEFAULT '{}',
    provenance JSONB NOT NULL DEFAULT '{}',
    revision BIGINT NOT NULL DEFAULT 1,
    completed BOOLEAN NOT NULL DEFAULT FALSE,
    started BOOLEAN NOT NULL DEFAULT FALSE,
    resume_candidate BOOLEAN NOT NULL DEFAULT TRUE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX agent_package_setups_org ON agent_package_setups(org_id);
CREATE UNIQUE INDEX agent_package_setups_pending_template
    ON agent_package_setups(org_id, template_digest) WHERE NOT completed AND resume_candidate;
