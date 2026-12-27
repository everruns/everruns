-- Retain historical channel IDs and encrypted configuration. No retired
-- channel should accept traffic, even during a rolling upgrade.
UPDATE agent_channels
SET enabled = false, status = 'disabled', updated_at = now()
WHERE channel_type = 'public_chat' AND (enabled OR status <> 'disabled');

ALTER TABLE agent_channels ADD CONSTRAINT agent_channels_public_chat_retired
    CHECK (channel_type <> 'public_chat' OR (NOT enabled AND status = 'disabled'));
