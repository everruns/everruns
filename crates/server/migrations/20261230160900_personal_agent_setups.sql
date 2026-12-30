-- What one person changed about an agent, for their own conversations with it.
-- The agent stays the shared base; design:
-- knowledge/runtime-resources/personal-agents.md
CREATE TABLE public.agent_personal_setups (
    org_id bigint NOT NULL,
    agent_id uuid NOT NULL REFERENCES public.agents(id) ON DELETE CASCADE,
    actor_id uuid NOT NULL,
    instructions text DEFAULT '' NOT NULL,
    -- IDs of capabilities the person turned on; the agent's current list of
    -- allowed ones is applied when a session is built.
    capabilities text[] DEFAULT '{}'::text[] NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (agent_id, actor_id),
    FOREIGN KEY (org_id, actor_id) REFERENCES public.actors(org_id, id) ON DELETE CASCADE
);

-- Whose setup a session was last given, so a message can tell whether the
-- session must be rebuilt first. No actor: the session runs the base alone.
CREATE TABLE public.session_personal_setups (
    session_id uuid PRIMARY KEY REFERENCES public.sessions(id) ON DELETE CASCADE,
    org_id bigint NOT NULL,
    actor_id uuid,
    revision bigint,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- A schedule that belongs to a person, not to the agent: it runs as them and
-- only they see it.
ALTER TABLE public.agent_triggers
    ADD COLUMN owner_actor_id uuid REFERENCES public.actors(id) ON DELETE CASCADE;

-- Names are unique among the agent's own triggers, and among each person's.
DROP INDEX public.agent_triggers_package_name_idx;
CREATE UNIQUE INDEX agent_triggers_package_name_idx
    ON public.agent_triggers (agent_id, package_name)
    WHERE package_name IS NOT NULL AND owner_actor_id IS NULL
      AND archived_at IS NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX agent_triggers_personal_name_idx
    ON public.agent_triggers (agent_id, owner_actor_id, package_name)
    WHERE owner_actor_id IS NOT NULL AND archived_at IS NULL AND deleted_at IS NULL;

-- A turn that runs as a person who is not there: their schedule fired. It may
-- use what they connected and may not change it. The time tells whether one
-- arrived while a turn the person started was still going.
ALTER TABLE public.runtime_invocations
    ADD COLUMN unattended boolean DEFAULT false NOT NULL,
    ADD COLUMN created_at timestamp with time zone DEFAULT now() NOT NULL;

-- A person's own browser, connected with `everruns browser`. One row per
-- connection; the newest open one is theirs to use.
-- Design: knowledge/integrations/personal-browser.md
CREATE TABLE public.personal_browsers (
    id uuid PRIMARY KEY,
    org_id bigint NOT NULL,
    actor_id uuid NOT NULL,
    name text NOT NULL,
    connected_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    closed_at timestamp with time zone,
    FOREIGN KEY (org_id, actor_id) REFERENCES public.actors(org_id, id) ON DELETE CASCADE
);
CREATE INDEX personal_browsers_open_idx
    ON public.personal_browsers (org_id, actor_id, connected_at DESC)
    WHERE closed_at IS NULL;

-- One action on its way to a connected browser and back. Both payloads are
-- cleared when the call ends; the session keeps what the agent saw.
CREATE TABLE public.personal_browser_calls (
    id uuid PRIMARY KEY,
    browser_id uuid NOT NULL REFERENCES public.personal_browsers(id) ON DELETE CASCADE,
    session_id uuid NOT NULL REFERENCES public.sessions(id) ON DELETE CASCADE,
    status text DEFAULT 'queued' NOT NULL
        CHECK (status IN ('queued', 'taken', 'answered', 'done', 'expired')),
    request jsonb,
    answer jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    taken_at timestamp with time zone,
    finished_at timestamp with time zone
);
CREATE INDEX personal_browser_calls_queue_idx
    ON public.personal_browser_calls (browser_id, created_at)
    WHERE status = 'queued';

-- The private memory of a person without an Everruns account (someone in
-- Slack) belongs to their actor. Linking an account makes it that user's.
ALTER TABLE public.memories
    ADD COLUMN owner_actor_id uuid REFERENCES public.actors(id);
ALTER TABLE public.memories DROP CONSTRAINT memories_scope_owner_shape;
ALTER TABLE public.memories ADD CONSTRAINT memories_scope_owner_shape CHECK (
    (scope = 'org' AND owner_agent_id IS NULL AND owner_user_id IS NULL AND owner_actor_id IS NULL AND owner_session_id IS NULL AND owner_room_id IS NULL)
    OR (scope IN ('agent', 'team') AND owner_agent_id IS NOT NULL AND owner_user_id IS NULL AND owner_actor_id IS NULL AND owner_session_id IS NULL AND owner_room_id IS NULL)
    OR (scope = 'user' AND owner_agent_id IS NULL AND (owner_user_id IS NULL) <> (owner_actor_id IS NULL) AND owner_session_id IS NULL AND owner_room_id IS NULL)
    OR (scope = 'run' AND owner_agent_id IS NULL AND owner_user_id IS NULL AND owner_actor_id IS NULL AND owner_session_id IS NOT NULL AND owner_room_id IS NULL)
    OR (scope = 'room' AND owner_agent_id IS NULL AND owner_user_id IS NULL AND owner_actor_id IS NULL AND owner_session_id IS NULL AND owner_room_id IS NOT NULL)
);
CREATE UNIQUE INDEX idx_memories_org_actor_scope_owner_active
    ON public.memories (org_id, owner_actor_id)
    WHERE scope = 'user' AND owner_actor_id IS NOT NULL AND status <> 'deleted';
