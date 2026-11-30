---
type: Test Case
title: "TC001: Discord conversations and recovery"
description: Verify Discord bot configuration, native user messages, scoped sessions and retained output across reconnects.
tags: [test-case, agents, discord, channels]
---

# TC001: Discord conversations and recovery

## Preconditions

- A canonical isolated stack, with explicit local auth mode, exact build revision and a real-model agent.
- An opted-in Discord bot, server and test channel with ordinary guild/message intents and send/history permissions.
- An opted-in human Discord member for provider-origin input. A bot message or a synthetic dispatch cannot substitute for that proof.
- A controlled transport fixture for ambiguous sends; never inject faults into another application's traffic.

## Test data

Use a unique run nonce. Ask the agent to return it and calculate 137 + 256.
Record only IDs, cursors and sanitized receipts; keep tokens and message contents out of published evidence.

## Steps

1. Add Discord through the agent's channel picker. Enter the fixture IDs, public key and bot token. Save, publish and verify the bot connects. GET the channel: its token is absent and its configured flag is true.
2. Edit the configured channel without re-entering its token. Verify the saved token remains configured. Reject invalid IDs/public keys and forged unsupported auth settings.
3. Mention the bot as the opted-in human. Verify a session with Discord origin, the expected agent/channel/organization and a real-model reply in the designated channel. Verify the nonce and calculation through provider readback.
4. Reply to the bot with its mention enabled. Verify the same session and earlier context. Another server, another native channel, an unmentioned message and another bot must not start a turn.
5. Reconnect and redeliver the same native message. Verify it creates no second turn. With two server replicas, verify only one Gateway owner; after owner expiry the other can claim it.
6. Exercise split output and a controlled failure after the first accepted part. Restart with the same store: retain the uncertain operation without repeating accepted parts. Verify automatic mentions remain disabled.
7. Pause the agent or unpublish its channel. Verify new events are ignored and pending output remains available for reconciliation. Republish and verify fresh credentials are used.
8. Clean up only this run's fixture messages/channel configuration and stop its local processes.

## Expected result

The [Discord channel contract](../../../integrations/discord.md) holds. Report actual native input and provider acceptance separately from mocks, synthetic dispatches and connection-only checks. A missing human fixture is an explicit native-input qualification gap, not a passing test.
