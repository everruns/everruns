-- GitHub repositories a person added to one agent, reached with their own
-- sign-in: [{"repo", "access", "ref"}].
ALTER TABLE public.agent_personal_setups
    ADD COLUMN repositories jsonb DEFAULT '[]'::jsonb NOT NULL;
