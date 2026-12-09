-- Owner decision (2026-12-08, confirmed 2026-12-09): people who use agents are
-- actors, with no "virtual" prefix anywhere. This renames the identity tables,
-- every *virtual_user* column, index, constraint, trigger and function, and the
-- stored `virtual_user` values (principal kind, resource scope, connection owner
-- scope, payment owner/subject type, change-history entity kind).
-- Old pods still running the previous release fail on these names until they
-- are replaced: the owner accepted that window.
-- Historical JSON (event metadata `type`, sandbox credentials) keeps the old
-- spelling; readers accept both.

-- 1. Checks that name the value or the columns: drop now, recreate renamed.
CREATE TEMP TABLE actor_rename_checks ON COMMIT DROP AS
SELECT conrelid::regclass::text AS tbl, conname, pg_get_constraintdef(oid) AS def
FROM pg_constraint
WHERE connamespace = 'public'::regnamespace
  AND contype = 'c'
  AND (pg_get_constraintdef(oid) ~ 'virtual_user' OR conname ~ 'virtual_user');

DO $$
DECLARE r record;
BEGIN
    FOR r IN SELECT * FROM actor_rename_checks LOOP
        EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I', r.tbl, r.conname);
    END LOOP;
END $$;

-- 2. Stored values. The owner-immutability guards would refuse a scope change,
-- so they stay off for these statements only.
ALTER TABLE resource_access DISABLE TRIGGER resource_owner_immutable;
ALTER TABLE virtual_user_connections DISABLE TRIGGER connection_owner_immutable;
UPDATE principals SET kind = 'actor' WHERE kind = 'virtual_user';
UPDATE resource_access SET scope = 'actor' WHERE scope = 'virtual_user';
UPDATE resource_grants SET consumer_scope = 'actor' WHERE consumer_scope = 'virtual_user';
UPDATE virtual_user_connections SET owner_scope = 'actor' WHERE owner_scope = 'virtual_user';
UPDATE payment_accounts SET owner_type = 'actor' WHERE owner_type = 'virtual_user';
UPDATE payment_policies SET subject_type = 'actor' WHERE subject_type = 'virtual_user';
UPDATE entity_changes SET entity_kind = 'actor' WHERE entity_kind = 'virtual_user';
UPDATE account_entity_changes SET entity_kind = 'actor' WHERE entity_kind = 'virtual_user';
ALTER TABLE resource_access ENABLE TRIGGER resource_owner_immutable;
ALTER TABLE virtual_user_connections ENABLE TRIGGER connection_owner_immutable;

-- 3. Tables, then columns, then every named index, constraint and trigger.
ALTER TABLE virtual_users RENAME TO actors;
ALTER TABLE virtual_user_connections RENAME TO actor_connections;
ALTER TABLE virtual_user_bindings RENAME TO actor_bindings;
ALTER TABLE virtual_user_preferences RENAME TO actor_preferences;

DO $$
DECLARE r record;
BEGIN
    FOR r IN
        SELECT c.table_name, c.column_name
        FROM information_schema.columns c
        JOIN pg_class t ON t.relname = c.table_name AND t.relnamespace = 'public'::regnamespace
        WHERE c.table_schema = 'public' AND c.column_name ~ 'virtual_user' AND t.relkind = 'r'
    LOOP
        EXECUTE format('ALTER TABLE %I RENAME COLUMN %I TO %I',
            r.table_name, r.column_name, replace(r.column_name, 'virtual_user', 'actor'));
    END LOOP;

    FOR r IN
        SELECT c.relname
        FROM pg_class c
        WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('i', 'S')
          AND c.relname ~ 'virtual_user'
          AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = c.oid AND k.conname = c.relname)
    LOOP
        EXECUTE format('ALTER INDEX %I RENAME TO %I', r.relname,
            replace(replace(r.relname, 'virtual_users', 'actors'), 'virtual_user', 'actor'));
    END LOOP;

    FOR r IN
        SELECT conrelid::regclass::text AS tbl, conname
        FROM pg_constraint
        WHERE connamespace = 'public'::regnamespace AND conname ~ 'virtual_user'
    LOOP
        EXECUTE format('ALTER TABLE %s RENAME CONSTRAINT %I TO %I', r.tbl, r.conname,
            replace(replace(r.conname, 'virtual_users', 'actors'), 'virtual_user', 'actor'));
    END LOOP;

    FOR r IN
        SELECT tgrelid::regclass::text AS tbl, tgname
        FROM pg_trigger
        WHERE NOT tgisinternal AND tgname ~ 'virtual_user'
    LOOP
        EXECUTE format('ALTER TRIGGER %I ON %s RENAME TO %I', r.tgname, r.tbl,
            replace(r.tgname, 'virtual_user', 'actor'));
    END LOOP;
END $$;

-- 4. Recreate the checks with the new value and column names.
DO $$
DECLARE r record;
BEGIN
    FOR r IN SELECT * FROM actor_rename_checks LOOP
        EXECUTE format('ALTER TABLE %s ADD CONSTRAINT %I %s',
            replace(replace(r.tbl, 'virtual_users', 'actors'), 'virtual_user', 'actor'),
            replace(replace(r.conname, 'virtual_users', 'actors'), 'virtual_user', 'actor'),
            replace(replace(r.def, 'virtual_users', 'actors'), 'virtual_user', 'actor'));
    END LOOP;
END $$;

-- 5. Function bodies name tables, columns and values as text, so rewrite each
-- one that mentions them (and rename the functions that carry the old name).
-- Triggers point at the function oid and keep working.
DO $$
DECLARE
    r record;
    def text;
BEGIN
    FOR r IN
        SELECT p.oid, p.proname, pg_get_function_identity_arguments(p.oid) AS args
        FROM pg_proc p
        WHERE p.pronamespace = 'public'::regnamespace
          AND p.prokind = 'f'
          AND (p.prosrc ~ 'virtual_user' OR p.proname ~ 'virtual_user')
    LOOP
        IF r.proname ~ 'virtual_user' THEN
            EXECUTE format('ALTER FUNCTION %I(%s) RENAME TO %I', r.proname, r.args,
                replace(replace(r.proname, 'virtual_users', 'actors'), 'virtual_user', 'actor'));
        END IF;
        def := pg_get_functiondef(r.oid);
        def := replace(replace(def, 'virtual_users', 'actors'), 'virtual_user', 'actor');
        EXECUTE def;
    END LOOP;
END $$;

-- 6. Column defaults that name an old value (actor_connections.owner_scope
-- defaulted to 'virtual_user', which the renamed check now refuses).
DO $$
DECLARE
    r record;
BEGIN
    FOR r IN
        SELECT c.relname AS tbl, a.attname AS col, pg_get_expr(d.adbin, d.adrelid) AS def
        FROM pg_attrdef d
        JOIN pg_class c ON c.oid = d.adrelid
        JOIN pg_attribute a ON a.attrelid = d.adrelid AND a.attnum = d.adnum
        WHERE c.relnamespace = 'public'::regnamespace
          AND pg_get_expr(d.adbin, d.adrelid) ~ 'virtual_user'
    LOOP
        EXECUTE format('ALTER TABLE %I ALTER COLUMN %I SET DEFAULT %s', r.tbl, r.col,
            replace(replace(r.def, 'virtual_users', 'actors'), 'virtual_user', 'actor'));
    END LOOP;
END $$;
