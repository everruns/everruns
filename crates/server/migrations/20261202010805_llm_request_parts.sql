-- llm_request_parts
--
-- The prompt of each model call, kept apart from its llm.generation event
-- (knowledge/execution/llm-request-store.md). An event stored a call's whole
-- prompt, so a turn of N calls stored its context N times; one turn's events
-- reached gigabytes and took API servers down on 2026-11-30. The event now
-- keeps a list of part digests, and each distinct part of a session's prompts
-- (one message, the tool list, one element of the provider body) is stored
-- once here: inline in `body`, or in object storage at `blob_key` when the
-- deployment has one. Rows go with their session; nothing else deletes them.
CREATE TABLE llm_request_parts (
    session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    digest TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    body BYTEA,
    blob_key TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (session_id, digest),
    CONSTRAINT llm_request_parts_one_location CHECK ((body IS NULL) <> (blob_key IS NULL))
);
