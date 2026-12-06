---
type: Architecture
title: Discord channels
description: Discord conversations use Channelkit on the shared host, with server-owned Gateway lifecycle and credentials.
tags: [integrations, channels, discord]
---

# Discord channels

Discord is a messaging channel on the [shared host](channels.md), using the
published Channelkit adapter through the [Discord bridge](../../crates/integrations/src/discord_channel.rs).
The host owns session binding, stable message deduplication, output checkpoints
and recovery. The server owns encrypted configuration and agent authorization.

## Conversation and transport boundary

A channel names one bot, server and native Discord channel, which may itself be
a native thread. Human mentions and readable replies to that bot are admitted;
bot messages, edits, other servers and other channels are ignored. The configured
native channel has one conversation. Child threads are not implicitly enrolled.

The [Gateway supervisor](../../crates/server/src/channels/discord/gateway.rs) connects
outward using deployment proxy/TLS settings and a fixed endpoint. It authenticates
the bot identity, handles heartbeats and reconnect/resume, and stops when
credentials, publication or agent availability change. A renewable database owner
prevents competing replica connections. Missing ownership stops intake. Native
message identity deduplicates dispatches across a fresh Gateway session.

Only authenticated, in-process dispatches can construct an inbound driver.
HTTP bodies, headers and paths cannot select trusted Gateway mode. No public
callback URL is required. Resume uses process-local session state; a restart
does not promise historical backfill. A connection receipt is not a durable
inbox guarantee.

## Replies and credentials

Channelkit constructs REST payloads through scoped host egress. Replies split
within Discord's text limit and disable automatic mentions. Confirmed parts are
checkpointed before another write. Ambiguous acceptance remains pending for
reconciliation, never a blind resend. Recovery re-resolves the live channel.

The bot token is write-only in responses and preserved when omitted on edit.
It never enters session events, delivery targets or worker requests. External
Discord actors are attribution, not Everruns identities or grants. Operators
must restrict the bot to people allowed to use this agent.

This surface provides text conversations, without slash commands, approval
buttons, attachment intake or native streaming. Approvals remain in Everruns.

## Qualification

Bridge tests cover scope, mentions, bot filtering, stable deduplication, text
limits, notification suppression and partial/unknown sends. Server tests cover
PostgreSQL owner fencing/expiry, channel attribution, deduplication and secret
preservation/redaction. Live checks use designated fixtures; native user-origin
evidence stays separate from synthetic dispatches. See [Channelkit migration](channelkit-migration.md).
