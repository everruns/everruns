-- Runtime capability extraction: durable composition and external maintenance.

-- One durable refresh receipt per source session and registered plane. A move
-- selects a new key; a stale worker cannot complete the new placement's receipt.
CREATE TABLE dp_runtime_refresh (
    session_id TEXT NOT NULL REFERENCES dp_session_summaries(session_id) ON DELETE CASCADE,
    data_plane_id TEXT NOT NULL REFERENCES data_planes(data_plane_id) ON UPDATE CASCADE ON DELETE CASCADE,
    org_id BIGINT NOT NULL,
    done BOOLEAN NOT NULL DEFAULT FALSE,
    claim_token UUID,
    lease_until TIMESTAMPTZ,
    retry_after TIMESTAMPTZ NOT NULL DEFAULT '-infinity',
    last_error TEXT,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (session_id, data_plane_id)
);


-- External maintenance owns execution-independent encrypted state. A wake is
-- a durable generic event-stream cursor; no conversation payload is retained.
CREATE TABLE dp_dreaming_work (
    session_id UUID PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    requested_version BIGINT NOT NULL DEFAULT 1,
    completed_version BIGINT NOT NULL DEFAULT 0,
    after_sequence INTEGER NOT NULL DEFAULT 0,
    imported BOOLEAN NOT NULL DEFAULT FALSE,
    imported_turn TEXT,
    lease_token UUID,
    leased_until TIMESTAMPTZ,
    retry_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX dp_dreaming_work_due ON dp_dreaming_work(retry_at,leased_until);
CREATE TABLE dp_dreaming_imports (
    session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    state_key TEXT NOT NULL,
    PRIMARY KEY(session_id,state_key)
);

CREATE TABLE dp_dreaming_turns (
    session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id TEXT NOT NULL,
    PRIMARY KEY(session_id,turn_id)
);


-- Schema support cannot silently downgrade when fresh worker capacity is absent.
ALTER TABLE data_planes ADD COLUMN runtime_protocol_floor SMALLINT NOT NULL DEFAULT 0
    CHECK (runtime_protocol_floor >= 0);

-- Older producers must not replace this authority row with a TenantPolicy or
-- a tombstone. The monetary policy has its separate ('policy','policy') key.
ALTER TABLE dp_config_items ADD CONSTRAINT dp_runtime_policy_body
    CHECK (kind <> 'policy' OR item_id <> 'runtime'
        OR (body IS NOT NULL AND COALESCE(body->>'kind' = 'RuntimePolicy', FALSE)));

CREATE FUNCTION dp_preserve_runtime_protocol_floor() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.runtime_protocol_floor < OLD.runtime_protocol_floor THEN
        RAISE EXCEPTION 'runtime protocol floor cannot decrease' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dp_preserve_runtime_protocol_floor
    BEFORE UPDATE OF runtime_protocol_floor ON data_planes
    FOR EACH ROW EXECUTE FUNCTION dp_preserve_runtime_protocol_floor();


-- The exact CP-authenticated wire stamp is part of a remote admission's
-- fingerprint. Keep one immutable winner for the full session lifetime; an
-- expiring command key or a rolled-back request cannot own this receipt.
CREATE TABLE dp_input_provenance (
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    message_id UUID NOT NULL,
    envelope_digest BYTEA NOT NULL CHECK (octet_length(envelope_digest) = 32),
    stamp_encrypted BYTEA NOT NULL CHECK (octet_length(stamp_encrypted) BETWEEN 1 AND 65536),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, session_id, message_id)
);
CREATE INDEX dp_input_provenance_session ON dp_input_provenance(session_id);

-- Neither changed inputs nor background re-encryption may replace a stamp
-- already admitted by the DP. Retained KEKs stay configured for these proofs.
CREATE FUNCTION dp_input_provenance_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW IS DISTINCT FROM OLD THEN
        RAISE EXCEPTION 'input provenance receipts are immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dp_input_provenance_immutable
    BEFORE UPDATE ON dp_input_provenance
    FOR EACH ROW EXECUTE FUNCTION dp_input_provenance_immutable();
