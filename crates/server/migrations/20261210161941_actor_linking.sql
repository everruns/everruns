-- Self-service linking: a person joins an external identity (Slack, GitHub)
-- to their console identity by proving they own it (knowledge/identity/actors).
-- Nothing is deleted: a linked-away actor is archived and points at the person.

ALTER TABLE public.actor_bindings
    ADD COLUMN linked_at timestamp with time zone,
    ADD COLUMN linked_by_user_id uuid REFERENCES public.users(id);

ALTER TABLE public.actors
    ADD COLUMN merged_into_actor_id uuid,
    ADD CONSTRAINT actors_merged_into_fk FOREIGN KEY (org_id, merged_into_actor_id)
        REFERENCES public.actors(org_id, id),
    ADD CONSTRAINT actors_not_merged_into_self CHECK (merged_into_actor_id IS DISTINCT FROM id);
CREATE INDEX actors_merged_into_idx ON public.actors (org_id, merged_into_actor_id)
    WHERE merged_into_actor_id IS NOT NULL;

-- One pending proof per attempt. The code is stored hashed; the proof fields
-- are filled by the provider side (a Slack DM, a GitHub sign-in).
CREATE TABLE public.actor_link_requests (
    id uuid DEFAULT public.uuidv7() NOT NULL PRIMARY KEY,
    org_id bigint NOT NULL REFERENCES public.organizations(org_id),
    user_id uuid NOT NULL REFERENCES public.users(id),
    actor_id uuid NOT NULL,
    provider text NOT NULL CHECK (provider IN ('slack', 'github')),
    code_hash bytea,
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'proved', 'linked', 'cancelled')),
    realm text,
    subject text,
    display_name text,
    created_at timestamp with time zone NOT NULL DEFAULT now(),
    proved_at timestamp with time zone,
    expires_at timestamp with time zone NOT NULL,
    FOREIGN KEY (org_id, actor_id) REFERENCES public.actors(org_id, id)
);
CREATE UNIQUE INDEX actor_link_requests_code ON public.actor_link_requests (code_hash)
    WHERE code_hash IS NOT NULL AND status = 'pending';
CREATE INDEX actor_link_requests_user ON public.actor_link_requests (org_id, user_id, created_at DESC);
