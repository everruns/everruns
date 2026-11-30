-- application_collaboration
-- Runtime collaboration is independent of publication/navigation revisions.
CREATE TABLE application_participants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID NOT NULL REFERENCES applications(id),
    virtual_user_id UUID NOT NULL REFERENCES virtual_users(id),
    kind TEXT NOT NULL CHECK (kind IN ('person','agent')),
    handle TEXT NOT NULL CHECK (handle ~ '^[a-z][a-z0-9-]{1,47}$'),
    name TEXT NOT NULL,
    active BOOLEAN NOT NULL DEFAULT true,
    can_post BOOLEAN NOT NULL DEFAULT true,
    can_create BOOLEAN NOT NULL DEFAULT false,
    can_invite BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE(application_id,virtual_user_id), UNIQUE(application_id,handle),
    UNIQUE(application_id,id)
);
CREATE TABLE application_agent_grants (
    id UUID PRIMARY KEY,
    application_id UUID NOT NULL,
    participant_id UUID NOT NULL,
    secret_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY(application_id,participant_id) REFERENCES application_participants(application_id,id)
);
CREATE TABLE application_access_audit (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    application_id UUID NOT NULL REFERENCES applications(id),
    participant_id UUID NOT NULL REFERENCES application_participants(id),
    grant_id UUID REFERENCES application_agent_grants(id),
    actor_user_id UUID REFERENCES users(id),
    action TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE TABLE application_rooms (
    room_id UUID PRIMARY KEY REFERENCES rooms(id),
    application_id UUID NOT NULL REFERENCES applications(id),
    slug TEXT NOT NULL,
    visibility TEXT NOT NULL DEFAULT 'application' CHECK (visibility IN ('application','restricted')),
    creator_id UUID,
    dynamic BOOLEAN NOT NULL DEFAULT false,
    external_ref TEXT,
    idempotency_key TEXT,
    request_hash TEXT,
    FOREIGN KEY(application_id,creator_id) REFERENCES application_participants(application_id,id),
    UNIQUE(application_id,slug), UNIQUE(application_id,external_ref),
    UNIQUE(application_id,creator_id,idempotency_key)
);
INSERT INTO application_rooms(room_id,application_id,slug)
SELECT room_id,application_id,slug FROM application_resources WHERE room_id IS NOT NULL;

-- Keep publisher bindings and runtime ownership consistent on every write path.
CREATE FUNCTION application_room_binding() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        DELETE FROM application_rooms WHERE room_id=OLD.room_id AND NOT dynamic;
        RETURN OLD;
    END IF;
    IF NEW.room_id IS NOT NULL THEN
        IF EXISTS(SELECT 1 FROM application_rooms WHERE room_id=NEW.room_id AND dynamic AND slug<>NEW.slug) THEN
            RAISE check_violation USING MESSAGE='Use the runtime Room canonical slug';
        END IF;
        INSERT INTO application_rooms(room_id,application_id,slug)
        VALUES(NEW.room_id,NEW.application_id,NEW.slug)
        ON CONFLICT(room_id) DO UPDATE SET slug=CASE WHEN application_rooms.dynamic THEN application_rooms.slug ELSE EXCLUDED.slug END
        WHERE application_rooms.application_id=EXCLUDED.application_id;
        IF NOT FOUND THEN RAISE unique_violation USING MESSAGE='Room belongs to another Application'; END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER application_room_binding_insert AFTER INSERT ON application_resources
FOR EACH ROW EXECUTE FUNCTION application_room_binding();
CREATE TRIGGER application_room_binding_delete AFTER DELETE ON application_resources
FOR EACH ROW EXECUTE FUNCTION application_room_binding();

CREATE TABLE application_deliveries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    application_id UUID NOT NULL,
    participant_id UUID NOT NULL,
    room_id UUID NOT NULL REFERENCES rooms(id),
    message_id UUID NOT NULL REFERENCES room_messages(id),
    acknowledged_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY(application_id,participant_id) REFERENCES application_participants(application_id,id),
    UNIQUE(participant_id,message_id)
);
CREATE INDEX application_deliveries_pending ON application_deliveries(participant_id,created_at,id)
WHERE acknowledged_at IS NULL;
CREATE TABLE application_room_wakes (
    message_id UUID PRIMARY KEY REFERENCES room_messages(id),
    room_id UUID NOT NULL REFERENCES rooms(id),
    lease_id UUID,
    lease_until TIMESTAMPTZ,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts INTEGER NOT NULL DEFAULT 0,
    delivered_at TIMESTAMPTZ
);
CREATE TABLE application_room_wake_receipts (
    message_id UUID NOT NULL REFERENCES room_messages(id),
    member_id UUID NOT NULL REFERENCES room_members(id),
    PRIMARY KEY(message_id,member_id)
);
CREATE TABLE application_room_outbound (
    source_ref TEXT PRIMARY KEY,
    session_id UUID NOT NULL REFERENCES sessions(id),
    text TEXT NOT NULL,
    lease_id UUID,
    lease_until TIMESTAMPTZ,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts INTEGER NOT NULL DEFAULT 0,
    delivered_at TIMESTAMPTZ
);
-- V1 captures outgoing room messages in the event transaction itself. V2's
-- acknowledged feed performs the equivalent insert before advancing its cursor.
CREATE FUNCTION application_capture_outbound() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.event_type='conversation.message' AND NEW.data->>'text' IS NOT NULL THEN
        INSERT INTO application_room_outbound(source_ref,session_id,text)
        SELECT COALESCE(NEW.data->>'message_id',NEW.id::text),NEW.session_id,NEW.data->>'text'
        WHERE EXISTS(SELECT 1 FROM room_agent_sessions s JOIN application_rooms r ON r.room_id=s.room_id WHERE s.session_id=NEW.session_id)
        ON CONFLICT(source_ref) DO NOTHING;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER application_capture_outbound AFTER INSERT ON events
FOR EACH ROW EXECUTE FUNCTION application_capture_outbound();
-- A committed post always has recoverable attention deliveries, including posts
-- made by hosted agents or through the operator API.
CREATE FUNCTION application_deliver_message() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO application_room_wakes(message_id,room_id)
    SELECT NEW.id,NEW.room_id WHERE NEW.author_member_id IS NOT NULL AND EXISTS(SELECT 1 FROM application_rooms WHERE room_id=NEW.room_id)
    ON CONFLICT(message_id) DO NOTHING;
    INSERT INTO application_deliveries(application_id,participant_id,room_id,message_id)
    SELECT p.application_id,p.id,NEW.room_id,NEW.id
    FROM application_room_members b
    JOIN application_participants p ON p.application_id=b.application_id AND p.virtual_user_id=b.virtual_user_id
    JOIN application_rooms r ON r.application_id=p.application_id AND r.room_id=b.room_id
    JOIN room_members m ON m.id=b.member_id
    WHERE NEW.author_member_id IS NOT NULL AND b.room_id=NEW.room_id AND p.active AND p.kind='agent' AND m.left_at IS NULL
      AND NEW.hops < COALESCE((SELECT (settings->'loop_limits'->>'max_hops')::int FROM rooms WHERE id=NEW.room_id),6)
      AND m.id IS DISTINCT FROM NEW.author_member_id
      AND (m.id=ANY(NEW.mentions) OR (NEW.thread_id IS NOT NULL AND EXISTS (
          SELECT 1 FROM room_messages prior WHERE prior.room_id=NEW.room_id
          AND (prior.id=NEW.thread_id OR prior.thread_id=NEW.thread_id)
          AND (prior.author_member_id=m.id OR m.id=ANY(prior.mentions)))))
    ON CONFLICT(participant_id,message_id) DO NOTHING;
    RETURN NEW;
END $$;
CREATE TRIGGER application_deliver_message AFTER INSERT ON room_messages
FOR EACH ROW EXECUTE FUNCTION application_deliver_message();
