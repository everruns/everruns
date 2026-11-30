-- Human-readable slugs belong to an organization. Public host bindings belong to
-- one Application permanently; a display-name edit never changes its address.
ALTER TABLE applications DROP CONSTRAINT applications_slug_key;
ALTER TABLE applications ADD CONSTRAINT applications_org_slug_key UNIQUE (org_id, slug);
ALTER TABLE applications ADD COLUMN default_host_label TEXT;

CREATE TABLE application_host_bindings (
    host_label TEXT PRIMARY KEY CHECK (host_label ~ '^[a-z][a-z0-9-]{1,61}[a-z0-9]$'),
    application_id UUID NOT NULL REFERENCES applications(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (host_label, application_id)
);
CREATE INDEX application_host_bindings_application ON application_host_bindings(application_id);

-- Reserve every old address before generating defaults. This also preserves
-- links to Applications that were unpublished or archived before this migration.
INSERT INTO application_host_bindings (host_label, application_id)
SELECT slug, id FROM applications;

DO $$
DECLARE
    app RECORD;
    candidate TEXT;
BEGIN
    FOR app IN SELECT id, slug FROM applications LOOP
        LOOP
            candidate := app.slug || '-' || left(replace(gen_random_uuid()::text, '-', ''), 12);
            INSERT INTO application_host_bindings (host_label, application_id)
            VALUES (candidate, app.id) ON CONFLICT (host_label) DO NOTHING;
            EXIT WHEN FOUND;
        END LOOP;
        UPDATE applications SET default_host_label = candidate WHERE id = app.id;
    END LOOP;
END $$;

ALTER TABLE applications ALTER COLUMN default_host_label SET NOT NULL;
-- A default must resolve to the same Application as every alias. Deferral lets
-- creation reserve a collision-free binding before inserting the Application.
ALTER TABLE applications ADD CONSTRAINT applications_default_host_binding
    FOREIGN KEY (default_host_label, id)
    REFERENCES application_host_bindings(host_label, application_id)
    DEFERRABLE INITIALLY DEFERRED;
