-- Shell scripts a person saved for one agent and runs by name:
-- [{"name", "description", "input_schema", "body"}].
ALTER TABLE public.agent_personal_setups
    ADD COLUMN scripts jsonb DEFAULT '[]'::jsonb NOT NULL;
