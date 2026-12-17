-- no-transaction
-- `dataplane move-inline-prompts` walks `llm.generation` events in id order,
-- 50 at a time. Without this index each batch read the whole events table
-- (only `event_type` was indexed), so on prod one batch took minutes and the
-- dry run held database CPU above 80% (2026-12-17). With it each run reads
-- every `llm.generation` row once. The predicate does not look into `data`,
-- so building the index never reads the large payloads.
CREATE INDEX CONCURRENTLY idx_events_llm_generation ON events(id)
    WHERE event_type = 'llm.generation';
