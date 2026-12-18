-- Organization control over connected AI clients (external MCP clients acting
-- as a member on /mcp). knowledge/integrations/mcp-connected-clients.md,
-- "Organization control".
--
-- A grant is the member's; these tables are the organization's. They never
-- change a grant: they decide, per request, whether the grant may act in this
-- organization. Rules are soft-removed (removed_at), never deleted.

CREATE TABLE org_mcp_client_policies (
    org_id BIGINT PRIMARY KEY REFERENCES organizations(org_id) ON DELETE CASCADE,
    -- any: every client a member approves.
    -- verified: only clients identified by a Client ID Metadata Document.
    -- approved: only clients an admin allowed.
    mode TEXT NOT NULL DEFAULT 'any' CHECK (mode IN ('any', 'verified', 'approved')),
    updated_by UUID,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE org_mcp_client_rules (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    client_id TEXT NOT NULL,
    -- NULL: the rule covers every member. Set: one member's use of the client
    -- (only 'block', the admin's "Remove").
    user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    decision TEXT NOT NULL CHECK (decision IN ('allow', 'block')),
    created_by UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    removed_by UUID,
    removed_at TIMESTAMPTZ,
    CHECK (user_id IS NULL OR decision = 'block')
);

CREATE UNIQUE INDEX org_mcp_client_rules_active_key
    ON org_mcp_client_rules (org_id, client_id, COALESCE(user_id, '00000000-0000-0000-0000-000000000000'::uuid))
    WHERE removed_at IS NULL;
