-- Client ID Metadata Documents (CIMD) on the MCP authorization server.
-- knowledge/integrations/mcp.md, "Client ID Metadata Documents".
--
-- A CIMD client's `client_id` is the HTTPS URL of its metadata document. Its
-- row is a cache of that document, refreshed on every authorization request
-- once stale, so grants, codes and refresh tokens keep keying on client_id.
-- Registered (DCR) clients gain the same display fields (RFC 7591 metadata).

ALTER TABLE oauth_clients
    ADD COLUMN source TEXT NOT NULL DEFAULT 'registered'
        CHECK (source IN ('registered', 'metadata_document')),
    ADD COLUMN client_uri TEXT,
    ADD COLUMN logo_uri TEXT,
    ADD COLUMN tos_uri TEXT,
    ADD COLUMN policy_uri TEXT,
    -- The logo, fetched once and served from our origin as a data: URL, so
    -- consent and settings pages never load a third-party image.
    ADD COLUMN logo_data_url TEXT,
    ADD COLUMN token_endpoint_auth_method TEXT NOT NULL DEFAULT 'client_secret_post',
    ADD COLUMN jwks_uri TEXT,
    ADD COLUMN jwks JSONB,
    ADD COLUMN metadata_fetched_at TIMESTAMPTZ;
