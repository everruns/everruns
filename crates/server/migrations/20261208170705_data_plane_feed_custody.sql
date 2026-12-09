-- Ack means custody of these records, not completion of external effects.
CREATE TABLE dp_feed_inbox_capacity (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    pending_bytes BIGINT NOT NULL DEFAULT 0 CHECK (pending_bytes BETWEEN 0 AND 1073741824),
    pending_records BIGINT NOT NULL DEFAULT 0 CHECK (pending_records BETWEEN 0 AND 262144)
);
INSERT INTO dp_feed_inbox_capacity (singleton) VALUES (TRUE);

-- A single org cannot consume the global backlog allowance.
CREATE TABLE dp_feed_inbox_org_capacity (
    org_id BIGINT PRIMARY KEY REFERENCES organizations(org_id) ON DELETE CASCADE,
    pending_bytes BIGINT NOT NULL DEFAULT 0 CHECK (pending_bytes BETWEEN 0 AND 67108864),
    pending_records BIGINT NOT NULL DEFAULT 0 CHECK (pending_records BETWEEN 0 AND 32768)
);

CREATE TABLE dp_feed_inbox (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    record_index BIGINT NOT NULL,
    record_ordinal BIGINT NOT NULL,
    data_plane TEXT NOT NULL REFERENCES data_planes(data_plane_id) ON UPDATE CASCADE ON DELETE RESTRICT,
    shard TEXT NOT NULL,
    org_id BIGINT REFERENCES organizations(org_id) ON DELETE RESTRICT,
    scope TEXT NOT NULL,
    body JSONB NOT NULL,
    bytes BIGINT NOT NULL CHECK (bytes >= 0),
    core_done BOOLEAN NOT NULL DEFAULT FALSE,
    completed BOOLEAN NOT NULL DEFAULT FALSE,
    ack_blocking BOOLEAN NOT NULL DEFAULT FALSE,
    needs_effects BOOLEAN NOT NULL,
    post_step SMALLINT NOT NULL DEFAULT 0,
    event_after INTEGER,
    available_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts INTEGER NOT NULL DEFAULT 0,
    first_failed_at TIMESTAMPTZ,
    last_error TEXT,
    UNIQUE (source, incarnation, record_index, record_ordinal),
    FOREIGN KEY (source, incarnation) REFERENCES dp_feed_sources(source, incarnation)
);
CREATE INDEX dp_feed_inbox_due ON dp_feed_inbox(scope, core_done, id);
CREATE INDEX dp_feed_inbox_ack_barrier
    ON dp_feed_inbox(source, incarnation, record_index, record_ordinal)
    WHERE ack_blocking AND NOT completed;

-- Each org's core lane can advance independently of its external side effects.
-- Rows, rather than advisory locks, fence ownership across CP replicas.
CREATE TABLE dp_feed_inbox_lanes (
    scope TEXT NOT NULL,
    post BOOLEAN NOT NULL,
    ready_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_served_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity',
    lease UUID,
    leased_until TIMESTAMPTZ NOT NULL DEFAULT '-infinity',
    PRIMARY KEY (scope, post)
);
CREATE INDEX dp_feed_inbox_lanes_due
    ON dp_feed_inbox_lanes(post, ready_at, last_served_at);

-- Statement triggers count only actual inserts (including ON CONFLICT retries)
-- and release capacity on every deletion. Pending custody restricts organization
-- and original-plane deletion until processing and source retirement finish.
CREATE FUNCTION dp_feed_inbox_added() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE public.dp_feed_inbox_capacity
       SET pending_bytes = pending_bytes + (SELECT COALESCE(sum(bytes), 0) FROM added),
           pending_records = pending_records + (SELECT count(*) FROM added)
     WHERE singleton;
    INSERT INTO public.dp_feed_inbox_org_capacity (org_id, pending_bytes, pending_records)
    SELECT org_id, sum(bytes), count(*) FROM added WHERE org_id IS NOT NULL
     GROUP BY org_id ORDER BY org_id
    ON CONFLICT (org_id) DO UPDATE SET
        pending_bytes = dp_feed_inbox_org_capacity.pending_bytes + excluded.pending_bytes,
        pending_records = dp_feed_inbox_org_capacity.pending_records + excluded.pending_records;
    RETURN NULL;
END;
$$;
CREATE TRIGGER dp_feed_inbox_added
AFTER INSERT ON dp_feed_inbox REFERENCING NEW TABLE AS added
FOR EACH STATEMENT EXECUTE FUNCTION dp_feed_inbox_added();

CREATE FUNCTION dp_feed_inbox_removed() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    UPDATE public.dp_feed_inbox_capacity
       SET pending_bytes = pending_bytes - (SELECT COALESCE(sum(bytes), 0) FROM removed),
           pending_records = pending_records - (SELECT count(*) FROM removed)
     WHERE singleton;
    UPDATE public.dp_feed_inbox_org_capacity AS budget
       SET pending_bytes = budget.pending_bytes - deleted.bytes,
           pending_records = budget.pending_records - deleted.records
      FROM (SELECT org_id, sum(bytes) AS bytes, count(*) AS records
              FROM removed WHERE org_id IS NOT NULL GROUP BY org_id) AS deleted
     WHERE budget.org_id = deleted.org_id;
    RETURN NULL;
END;
$$;
CREATE TRIGGER dp_feed_inbox_removed
AFTER DELETE ON dp_feed_inbox REFERENCING OLD TABLE AS removed
FOR EACH STATEMENT EXECUTE FUNCTION dp_feed_inbox_removed();
-- Ingress readiness never updates the lease tuple a worker holds across a
-- projection transaction. Only a newly inserted wake creates a lease row.
CREATE TABLE dp_feed_inbox_wakes (
    scope TEXT NOT NULL,
    post BOOLEAN NOT NULL,
    ready_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (scope, post)
);
CREATE INDEX dp_feed_inbox_wakes_due ON dp_feed_inbox_wakes(post, ready_at);
CREATE FUNCTION dp_feed_inbox_wake_created() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO public.dp_feed_inbox_lanes(scope, post) VALUES (NEW.scope, NEW.post)
    ON CONFLICT (scope, post) DO NOTHING;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dp_feed_inbox_wake_created AFTER INSERT ON dp_feed_inbox_wakes
FOR EACH ROW EXECUTE FUNCTION dp_feed_inbox_wake_created();

-- Only mutable resource/lease projections require accepted-order serialization.
-- Immutable Subagent creation can pass a waiting resource to satisfy its parent
-- dependency. Ingest-time id is not a cross-shard causal revision.
ALTER TABLE dp_feed_inbox ADD COLUMN projection_session TEXT
    GENERATED ALWAYS AS (CASE WHEN body->>'type' IN ('SessionResource', 'Lease')
        THEN body->>'session_id' END) STORED;
CREATE INDEX dp_feed_inbox_projection_fifo
    ON dp_feed_inbox(scope, projection_session, id)
    WHERE NOT core_done AND projection_session IS NOT NULL;

-- A high-water projection alone cannot count late, previously unseen summaries.
CREATE TABLE dp_feed_session_counter_receipts (
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    session_version BIGINT NOT NULL CHECK (session_version >= 0),
    PRIMARY KEY (org_id, session_id, session_version)
);

-- Old control-plane CLIs do not know the new inbox. Retain custody on their
-- UPDATE too; new workers share this org row before projection/receipt writes.
CREATE FUNCTION dp_feed_guard_return_to_v1() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF OLD.returned_at IS NULL AND NEW.returned_at IS NOT NULL
       AND EXISTS (SELECT 1 FROM public.dp_feed_inbox WHERE org_id = NEW.org_id) THEN
        RAISE EXCEPTION 'organization still has acknowledged feed custody'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dp_feed_guard_return_to_v1
BEFORE UPDATE OF returned_at ON dp_orgs
FOR EACH ROW EXECUTE FUNCTION dp_feed_guard_return_to_v1();
-- Add to the canonical async custody migration through just new-migration.
-- Metadata and bodies share the existing global custody budget; bodies can
-- drain before finalization, so a large population need not fit in memory/DB.
CREATE TABLE dp_feed_health_assemblies (
    source TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    record_index BIGINT NOT NULL,
    record_ordinal BIGINT NOT NULL,
    data_plane TEXT NOT NULL REFERENCES data_planes(data_plane_id) ON UPDATE CASCADE ON DELETE RESTRICT,
    shard TEXT NOT NULL,
    header JSONB NOT NULL,
    org_count BIGINT NOT NULL CHECK (org_count BETWEEN 0 AND 67108864),
    population_sha256 TEXT NOT NULL CHECK (length(population_sha256) = 64),
    received_parts INTEGER NOT NULL DEFAULT 0 CHECK (received_parts BETWEEN 0 AND 65536),
    org_id BIGINT CHECK (org_id IS NULL),
    bytes BIGINT NOT NULL CHECK (bytes BETWEEN 0 AND 65536),
    PRIMARY KEY (source, incarnation),
    FOREIGN KEY (source, incarnation) REFERENCES dp_feed_sources(source, incarnation)
);
CREATE TABLE dp_feed_health_receipts (
    source TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    part_index INTEGER NOT NULL CHECK (part_index BETWEEN 0 AND 65535),
    org_count BIGINT NOT NULL CHECK (org_count BETWEEN 1 AND 1024),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    org_id BIGINT CHECK (org_id IS NULL),
    bytes BIGINT NOT NULL DEFAULT 256 CHECK (bytes = 256),
    PRIMARY KEY (source, incarnation, part_index),
    FOREIGN KEY (source, incarnation) REFERENCES dp_feed_health_assemblies(source, incarnation) ON DELETE CASCADE
);
-- Deliberately independent of the assembly: finalize can discard tiny receipts
-- without discarding the still-pending, acknowledged population bodies.
CREATE TABLE dp_feed_health_inbox (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source TEXT NOT NULL,
    incarnation BIGINT NOT NULL,
    data_plane TEXT NOT NULL REFERENCES data_planes(data_plane_id) ON UPDATE CASCADE ON DELETE RESTRICT,
    shard TEXT NOT NULL,
    report_id TEXT NOT NULL,
    body JSONB NOT NULL,
    org_id BIGINT CHECK (org_id IS NULL),
    bytes BIGINT NOT NULL CHECK (bytes BETWEEN 0 AND 8388608),
    available_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    FOREIGN KEY (source, incarnation) REFERENCES dp_feed_sources(source, incarnation)
);
CREATE INDEX dp_feed_health_inbox_due ON dp_feed_health_inbox(available_at, id);
DO $$
DECLARE target TEXT;
BEGIN
    FOREACH target IN ARRAY ARRAY['dp_feed_health_assemblies','dp_feed_health_receipts','dp_feed_health_inbox'] LOOP
        EXECUTE format('CREATE TRIGGER custody_added AFTER INSERT ON %I REFERENCING NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION dp_feed_inbox_added()', target);
        EXECUTE format('CREATE TRIGGER custody_removed AFTER DELETE ON %I REFERENCING OLD TABLE AS removed FOR EACH STATEMENT EXECUTE FUNCTION dp_feed_inbox_removed()', target);
    END LOOP;
END $$;

-- Choose the logical minute owner at custody admission, not at worker
-- scheduling time. Later source records cannot win while its first part retries.
CREATE TABLE monitoring_shard_report_owners (
    shard TEXT NOT NULL,
    minute TIMESTAMPTZ NOT NULL,
    report_id TEXT NOT NULL,
    PRIMARY KEY (shard,minute)
);

-- Admission compatibility for a mixed rollout: inline Health owner selection
-- is enforced by the database, including a CP still using the earlier enqueue
-- statement. Existing bounded pending rows are backfilled before the trigger
-- becomes visible. Report IDs use UTF-8 byte length and decimal position fields.
CREATE FUNCTION dp_feed_health_admitted() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE at_ms bigint;
BEGIN
    IF NEW.body->>'type'='Health' THEN
        at_ms := COALESCE((NEW.body->>'minute_unix_ms')::bigint,0);
        IF at_ms>0 THEN
            INSERT INTO public.monitoring_shard_report_owners(shard,minute,report_id)
            VALUES(NEW.source,to_timestamp(floor(at_ms::numeric/60000)::double precision*60),
                octet_length(NEW.source)::text || ':' || NEW.incarnation::text || ':' || NEW.record_index::text || ':' || NEW.record_ordinal::text || ':' || NEW.source)
            ON CONFLICT DO NOTHING;
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER dp_feed_health_admitted AFTER INSERT ON dp_feed_inbox
FOR EACH ROW EXECUTE FUNCTION dp_feed_health_admitted();
INSERT INTO monitoring_shard_report_owners(shard,minute,report_id)
SELECT DISTINCT ON(source,minute) source,minute,report_id FROM (
    SELECT source,id,to_timestamp(floor((body->>'minute_unix_ms')::numeric/60000)::double precision*60) AS minute,
        octet_length(source)::text || ':' || incarnation::text || ':' || record_index::text || ':' || record_ordinal::text || ':' || source AS report_id
    FROM dp_feed_inbox WHERE body->>'type'='Health' AND COALESCE((body->>'minute_unix_ms')::bigint,0)>0
) pending ORDER BY source,minute,id ON CONFLICT DO NOTHING;

-- One report identity owns a minute. Existing complete reports remain NULL;
-- no later multipart leader report can append a different population to it.
ALTER TABLE monitoring_shard_minutes ADD COLUMN population_report_id TEXT;
-- Mixed workers must not replace an admitted report with a legacy NULL
-- marker. New workers stamp the marker in the same header INSERT/UPSERT.
-- Existing reported historical NULL rows remain valid, including counters.
CREATE FUNCTION monitoring_shard_report_owner_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE chosen text;
BEGIN
    IF NEW.reported THEN
        IF TG_OP='UPDATE' AND OLD.reported
           AND NEW.population_report_id IS NOT DISTINCT FROM OLD.population_report_id THEN
            RETURN NEW;
        END IF;
        SELECT report_id INTO chosen FROM public.monitoring_shard_report_owners
          WHERE shard=NEW.shard AND minute=NEW.minute;
        IF chosen IS NOT NULL AND NEW.population_report_id IS DISTINCT FROM chosen THEN
            RAISE EXCEPTION 'Health minute has an admitted owner; legacy worker must retry after CP upgrade'
                USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER monitoring_shard_report_owner_fence
BEFORE INSERT OR UPDATE OF reported,population_report_id ON monitoring_shard_minutes
FOR EACH ROW EXECUTE FUNCTION monitoring_shard_report_owner_fence();

CREATE TABLE monitoring_shard_population_receipts (
    shard TEXT NOT NULL,
    minute TIMESTAMPTZ NOT NULL,
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    PRIMARY KEY (shard, minute, org_id),
    FOREIGN KEY (shard, minute) REFERENCES monitoring_shard_minutes(shard, minute) ON DELETE CASCADE
);

-- Causal projection floor, independent of transport cursor or shard Raft index.
CREATE TABLE dp_mutable_floors (
    org_id BIGINT NOT NULL REFERENCES organizations(org_id) ON DELETE CASCADE,
    session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    revision NUMERIC(20,0) NOT NULL DEFAULT 0 CHECK(revision>=0 AND revision<=18446744073709551615),
    stamp JSONB,
    PRIMARY KEY(org_id,session_id),
    CHECK((revision=0)=(stamp IS NULL))
);
CREATE TABLE dp_mutable_receipts (
    org_id BIGINT NOT NULL,
    session_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN('resource','lease')),
    key_hash TEXT NOT NULL,
    key_data JSONB NOT NULL CHECK(octet_length(key_data::text)<=8192),
    revision NUMERIC(20,0) NOT NULL CHECK(revision>0 AND revision<=18446744073709551615),
    stamp JSONB NOT NULL,
    digest JSONB NOT NULL,
    PRIMARY KEY(org_id,session_id,kind,key_hash),
    FOREIGN KEY(org_id,session_id) REFERENCES dp_mutable_floors(org_id,session_id) ON DELETE CASCADE
);
CREATE INDEX dp_mutable_receipts_revision ON dp_mutable_receipts(org_id,session_id,revision);
-- MutableReset deliberately has no projection_session FIFO key: its causal
-- floor must be able to obsolete an older mutable record retained in backoff.

-- A branch becomes a mutable epoch only after current-fleet quorum proof.
ALTER TABLE dp_mutable_floors ADD COLUMN authority JSONB;
ALTER TABLE dp_mutable_floors ADD COLUMN proof_boot TEXT;
ALTER TABLE dp_mutable_floors ADD COLUMN reconcile_ticket TEXT;
ALTER TABLE dp_mutable_floors ADD COLUMN reconcile_until TIMESTAMPTZ;

-- Preserve the full opaque restore branch in logical summary-counter identity.
-- Legacy writers/bodies remain in branch zero; replay transport stays separate.
ALTER TABLE dp_feed_session_counter_receipts ADD COLUMN history_branch NUMERIC(20,0)
    NOT NULL DEFAULT 0 CHECK (history_branch >= 0 AND history_branch <= 18446744073709551615);
ALTER TABLE dp_feed_session_counter_receipts
    DROP CONSTRAINT dp_feed_session_counter_receipts_pkey;
ALTER TABLE dp_feed_session_counter_receipts
    ADD PRIMARY KEY (org_id, session_id, history_branch, session_version);

-- A branch is a projection epoch only after the existing fleet proof authorizes
-- it. Legacy rows retain NULL and their historical numeric-version comparison.
ALTER TABLE dp_session_summaries ADD COLUMN history_branch NUMERIC(20,0)
    CHECK (history_branch >= 0 AND history_branch <= 18446744073709551615);
