-- Conversion is a separate durable stage. Citations retain the immutable
-- representation identity and element locator alongside text offsets.
ALTER TABLE knowledge_jobs DROP CONSTRAINT knowledge_jobs_kind_check;
ALTER TABLE knowledge_jobs ADD CONSTRAINT knowledge_jobs_kind_check CHECK(kind IN ('source','index','reindex','convert'));
ALTER TABLE knowledge_fragments ADD COLUMN location JSONB NOT NULL DEFAULT '{}';
