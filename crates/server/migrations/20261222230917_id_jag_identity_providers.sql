-- Enterprise sign-in for AI clients: Identity Assertion JWT Authorization
-- Grants (ID-JAG). knowledge/integrations/mcp-connected-clients.md,
-- "Enterprise sign-in (ID-JAG)".
--
-- An organization trusts an identity provider. A client presents an assertion
-- the provider signed and receives access to that organization only, as the
-- member the assertion names. Providers are soft-removed (removed_at), never
-- deleted.

CREATE TABLE org_identity_providers (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    -- The `iss` of its assertions, exactly as the provider writes it.
    issuer TEXT NOT NULL,
    -- The `tenant` claim, for providers that issue for many tenants under one
    -- issuer. NULL: assertions without a tenant.
    tenant TEXT,
    -- NULL: from the issuer's OpenID configuration.
    jwks_uri TEXT,
    -- The most a grant from this provider may give.
    max_access TEXT NOT NULL DEFAULT 'read_and_run'
        CHECK (max_access IN ('read_only', 'read_and_run')),
    created_by UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    removed_by UUID,
    removed_at TIMESTAMPTZ
);

-- One organization per issuer and tenant: an assertion must name exactly one.
CREATE UNIQUE INDEX org_identity_providers_active_issuer
    ON org_identity_providers (issuer, COALESCE(tenant, ''))
    WHERE removed_at IS NULL;

CREATE INDEX org_identity_providers_org ON org_identity_providers (org_id);

-- The member a provider subject was matched to, so later assertions match by
-- `sub` even if the email changes.
CREATE TABLE org_identity_provider_subjects (
    identity_provider_id UUID NOT NULL REFERENCES org_identity_providers(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_used_at TIMESTAMPTZ,
    PRIMARY KEY (identity_provider_id, subject)
);

-- A grant from a provider sits beside the member's own consent for the same
-- client: one consent grant per client and member, and one per provider.
ALTER TABLE oauth_grants
    ADD COLUMN identity_provider_id UUID REFERENCES org_identity_providers(id);

ALTER TABLE oauth_grants DROP CONSTRAINT oauth_grants_client_id_user_id_key;

CREATE UNIQUE INDEX oauth_grants_consent_key
    ON oauth_grants (client_id, user_id)
    WHERE identity_provider_id IS NULL;

CREATE UNIQUE INDEX oauth_grants_identity_provider_key
    ON oauth_grants (client_id, user_id, identity_provider_id)
    WHERE identity_provider_id IS NOT NULL;
