CREATE TABLE dp_link_credentials (
    id UUID NOT NULL UNIQUE DEFAULT uuidv7(),
    data_plane_id TEXT PRIMARY KEY REFERENCES data_planes(data_plane_id)
        ON UPDATE CASCADE ON DELETE CASCADE,
    wrapping_key_encrypted BYTEA NOT NULL,
    token_encrypted BYTEA NOT NULL,
    token_sha256 BYTEA NOT NULL UNIQUE CHECK (octet_length(token_sha256) = 32),
    signing_key_id TEXT NOT NULL UNIQUE,
    signing_jwks JSONB NOT NULL CHECK (jsonb_typeof(signing_jwks) = 'object'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- A live rename admits old/new labels for the same cryptographic authority.
CREATE TABLE dp_link_credential_aliases (
    alias_data_plane_id TEXT PRIMARY KEY REFERENCES data_planes(data_plane_id)
        ON UPDATE CASCADE ON DELETE CASCADE,
    data_plane_id TEXT NOT NULL REFERENCES dp_link_credentials(data_plane_id)
        ON UPDATE CASCADE ON DELETE CASCADE,
    CHECK (alias_data_plane_id <> data_plane_id)
);

-- Independent fleets may use the same local shard name. Keep cursor identities
-- separate and stable across a live plane rename.
CREATE TABLE dp_link_feed_owners (
    source TEXT NOT NULL,
    data_plane_id TEXT NOT NULL REFERENCES data_planes(data_plane_id)
        ON UPDATE CASCADE ON DELETE CASCADE,
    cursor_source TEXT NOT NULL UNIQUE DEFAULT ('dp-feed-' || gen_random_uuid()::text),
    PRIMARY KEY (data_plane_id, source)
);
