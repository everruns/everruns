-- discord_channels
-- Discord is a messaging channel. The expiring owner prevents replicas opening
-- competing Gateway sessions; credentials remain in encrypted channel config.
ALTER TABLE agent_channels DROP CONSTRAINT agent_channels_channel_type_check;
DO $$ BEGIN
  IF EXISTS (SELECT 1 FROM agent_channels WHERE channel_type = 'api_endpoint') THEN
    ALTER TABLE agent_channels ADD CONSTRAINT agent_channels_channel_type_check
      CHECK (channel_type IN ('slack','discord','email','ag_ui','schedule','webhook','a2a','fcp','api_endpoint','public_chat','voice','api','poppy','work_chat'));
  ELSE
    ALTER TABLE agent_channels ADD CONSTRAINT agent_channels_channel_type_check
      CHECK (channel_type IN ('slack','discord','email','ag_ui','schedule','webhook','a2a','fcp','public_chat','voice','api','poppy','work_chat'));
  END IF;
END $$;
CREATE TABLE discord_gateway_leases (
  channel_id UUID PRIMARY KEY REFERENCES agent_channels(id) ON DELETE CASCADE,
  owner UUID NOT NULL,
  expires_at TIMESTAMPTZ NOT NULL
);

ALTER TABLE sessions DROP CONSTRAINT sessions_source_check;
ALTER TABLE sessions ADD CONSTRAINT sessions_source_check CHECK (source IN
('chat','playground','api','slack','discord','email','ag_ui','fcp','schedule','webhook','a2a','eval','subagent','room','unknown'));
