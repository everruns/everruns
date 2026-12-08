-- Roles for actors and agents (knowledge/runtime-resources/roles.md).
--
-- A role set is a named group of roles an agent picks through its `roles`
-- capability. An actor (a person) or an agent holds a role by an explicit
-- assignment; an actor also by a rule over one of its verified bindings
-- (provider + realm). Org membership
-- is untouched. Records are never purged: sets, roles and rules archive,
-- assignments revoke.

CREATE TABLE public.role_sets (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    name text NOT NULL,
    description text,
    -- Whether a person holding no role of this set may start turns.
    everyone_steers boolean DEFAULT true NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    archived_at timestamp with time zone,
    CONSTRAINT role_sets_name_check CHECK (char_length(btrim(name)) BETWEEN 1 AND 64)
);
CREATE UNIQUE INDEX role_sets_org_name_unique
    ON public.role_sets (org_id, lower(name)) WHERE archived_at IS NULL;

CREATE TABLE public.roles (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    role_set_id uuid NOT NULL REFERENCES public.role_sets(id),
    name text NOT NULL,
    description text,
    -- Holders may wake the agent and give it work.
    can_steer boolean DEFAULT true NOT NULL,
    -- Names of roles in the same set holders may assign and remove.
    assignable_roles text[] DEFAULT '{}'::text[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    archived_at timestamp with time zone,
    CONSTRAINT roles_name_check CHECK (char_length(btrim(name)) BETWEEN 1 AND 64)
);
CREATE UNIQUE INDEX roles_set_name_unique
    ON public.roles (role_set_id, lower(name)) WHERE archived_at IS NULL;
CREATE INDEX roles_org_idx ON public.roles (org_id);

CREATE TABLE public.role_assignments (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    role_id uuid NOT NULL REFERENCES public.roles(id),
    -- Who holds it: a person (an actor) or an agent, exactly one.
    actor_id uuid REFERENCES public.virtual_users(id),
    agent_id uuid REFERENCES public.agents(id),
    -- Who assigned it: a management user (console, API) or an actor (in
    -- conversation, through the `roles` capability).
    assigned_by_user_id uuid,
    assigned_by_actor_id uuid,
    reason text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_at timestamp with time zone,
    revoked_by_user_id uuid,
    revoked_by_actor_id uuid,
    CONSTRAINT role_assignments_one_holder CHECK ((actor_id IS NULL) <> (agent_id IS NULL))
);
CREATE UNIQUE INDEX role_assignments_active_actor_unique
    ON public.role_assignments (role_id, actor_id) WHERE revoked_at IS NULL AND actor_id IS NOT NULL;
CREATE UNIQUE INDEX role_assignments_active_agent_unique
    ON public.role_assignments (role_id, agent_id) WHERE revoked_at IS NULL AND agent_id IS NOT NULL;
CREATE INDEX role_assignments_actor_idx
    ON public.role_assignments (actor_id) WHERE revoked_at IS NULL;
CREATE INDEX role_assignments_agent_idx
    ON public.role_assignments (agent_id) WHERE revoked_at IS NULL;

CREATE TABLE public.role_rules (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    role_id uuid NOT NULL REFERENCES public.roles(id),
    -- A virtual user with an active binding of this provider and realm holds
    -- the role (`slack` + team id, `everruns` + org id for console members).
    provider text NOT NULL,
    realm text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    archived_at timestamp with time zone,
    CONSTRAINT role_rules_provider_check CHECK (char_length(provider) BETWEEN 1 AND 64),
    CONSTRAINT role_rules_realm_check CHECK (char_length(realm) BETWEEN 1 AND 256)
);
CREATE UNIQUE INDEX role_rules_active_unique
    ON public.role_rules (role_id, provider, realm) WHERE archived_at IS NULL;
