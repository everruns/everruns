-- Skills a person saved for one agent, next to their instructions:
-- [{"name", "description", "instructions"}]. The plugins they added are refs
-- in `capabilities`.
ALTER TABLE public.agent_personal_setups
    ADD COLUMN skills jsonb DEFAULT '[]'::jsonb NOT NULL;

-- Which installs of the person's plugins the session was given, so a plugin
-- that was updated or taken away reaches it with the next message.
ALTER TABLE public.session_personal_setups
    ADD COLUMN plugins text DEFAULT '' NOT NULL;
