-- Request defaults are tied to an organization model job, never a provider identity.
ALTER TABLE organization_settings
    ADD COLUMN default_model_request_defaults jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN small_model_request_defaults jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN coding_model_request_defaults jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN research_model_request_defaults jsonb NOT NULL DEFAULT '{}'::jsonb;

-- A spawned helper retains its chosen model and defaults across worker restarts.
ALTER TABLE sessions ADD COLUMN helper_model_binding jsonb;
