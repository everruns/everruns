-- Events stay append-only, with one exception the owner asked for
-- (2026-12-15): an `llm.generation` event stored with its prompt inline may
-- have that prompt moved to the session's request store
-- (knowledge/execution/llm-request-store.md, "Old events"). The rewrite runs
-- under `app.prompt_move` and may only replace the inline prompt with the
-- reference that names where it went: every other column, and every other
-- key of the payload, stays as it was. Anything else is refused as before.
CREATE FUNCTION prevent_event_update() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF current_setting('app.prompt_move', true) = 'true'
       AND OLD.event_type = 'llm.generation'
       AND (NEW.id, NEW.session_id, NEW.sequence, NEW.event_type, NEW.ts,
            NEW.context, NEW.metadata, NEW.tags, NEW.created_at,
            NEW.turn_resolution_id, NEW.turn_resolution_event_index)
           IS NOT DISTINCT FROM
           (OLD.id, OLD.session_id, OLD.sequence, OLD.event_type, OLD.ts,
            OLD.context, OLD.metadata, OLD.tags, OLD.created_at,
            OLD.turn_resolution_id, OLD.turn_resolution_event_index)
       AND COALESCE(OLD.data->'request', 'null'::jsonb) = 'null'::jsonb
       AND jsonb_typeof(NEW.data->'request') = 'object'
       AND NEW.data->'messages' = '[]'::jsonb
       AND NOT (NEW.data ? 'tools')
       AND NOT (NEW.data ? 'request_body')
       AND (NEW.data - 'messages' - 'tools' - 'request_body' - 'request')
           = (OLD.data - 'messages' - 'tools' - 'request_body' - 'request') THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'events are append-only: % operations are not allowed', TG_OP;
END;
$$;

DROP TRIGGER events_append_only_update ON events;
CREATE TRIGGER events_append_only_update BEFORE UPDATE ON events
    FOR EACH ROW EXECUTE FUNCTION prevent_event_update();
