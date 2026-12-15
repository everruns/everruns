-- managed_workload_identity
-- One active signing key per organisation. Retired keys retain public material only.
CREATE TABLE workload_signers (
    org_id bigint PRIMARY KEY REFERENCES organizations(org_id) ON DELETE CASCADE,
    issuer text UNIQUE NOT NULL,
    kid uuid NOT NULL UNIQUE,
    key_encrypted bytea NOT NULL,
    jwk jsonb NOT NULL,
    rotated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE workload_retired_keys (
    org_id bigint NOT NULL REFERENCES workload_signers(org_id) ON DELETE CASCADE,
    kid uuid NOT NULL,
    jwk jsonb NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(org_id, kid)
);
CREATE TABLE workload_bindings (
    org_id bigint NOT NULL REFERENCES workload_signers(org_id) ON DELETE CASCADE,
    agent text NOT NULL,
    policy jsonb NOT NULL,
    PRIMARY KEY(org_id, agent)
);
CREATE TABLE workload_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    event text NOT NULL,
    agent text,
    user_id uuid,
    session_id uuid,
    revision bigint,
    tool text
);
CREATE INDEX workload_events_org ON workload_events(org_id, id DESC);
