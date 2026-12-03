-- Emergency revocation immediately removes the key from the published JWKS.
ALTER TABLE dp_signing_keys ADD COLUMN revoked_at TIMESTAMPTZ;
