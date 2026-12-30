-- What people allowed an agent to do (knowledge/execution/permissions.md).
--
-- A yes from chat is its own record, never an edit of the agent's config.
-- Records are never purged: taking one back sets `revoked_at`, and a yes for
-- one call sets `used_at`.

CREATE TABLE public.permission_grants (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    -- Whose agent it is for; null in a chat without an agent.
    agent_id uuid REFERENCES public.agents(id),
    -- The chat it was given in. It limits the grant unless `scope` is always.
    session_id uuid NOT NULL REFERENCES public.sessions(id),
    -- The person it covers; null when it covers the agent itself.
    granted_for_actor_id uuid REFERENCES public.actors(id),
    -- The permission or group that was allowed, and the permissions it covers,
    -- fixed when it was given.
    permission text NOT NULL,
    title text NOT NULL,
    includes text[] NOT NULL,
    target_type text,
    target_id text,
    -- `agent` or `person`: whose account the action uses.
    acts_as text NOT NULL,
    scope text NOT NULL,
    -- The answered request, so one request records one grant.
    request_id text NOT NULL,
    -- The exact call a yes for one call is for.
    fingerprint text NOT NULL,
    -- Why, in the agent's own words.
    reason text,
    approved_by_user_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    used_at timestamp with time zone,
    revoked_at timestamp with time zone,
    revoked_by_user_id uuid,
    CONSTRAINT permission_grants_scope_check CHECK (scope IN ('once', 'chat', 'always')),
    CONSTRAINT permission_grants_acts_as_check CHECK (acts_as IN ('agent', 'person')),
    CONSTRAINT permission_grants_target_check CHECK ((target_type IS NULL) = (target_id IS NULL)),
    CONSTRAINT permission_grants_includes_check CHECK (cardinality(includes) BETWEEN 1 AND 100)
);
CREATE UNIQUE INDEX permission_grants_request_unique
    ON public.permission_grants (session_id, request_id);
CREATE INDEX permission_grants_live_agent_idx
    ON public.permission_grants (agent_id) WHERE revoked_at IS NULL AND scope = 'always';
CREATE INDEX permission_grants_live_session_idx
    ON public.permission_grants (session_id) WHERE revoked_at IS NULL;
CREATE INDEX permission_grants_org_idx
    ON public.permission_grants (org_id, created_at DESC);

-- What holders of a role may allow when an agent asks:
-- `[{"permission": "github.*", "up_to": "chat"}]`.
ALTER TABLE public.roles
    ADD COLUMN can_approve jsonb DEFAULT '[]'::jsonb NOT NULL;
