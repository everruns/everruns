---
title: Discord
description: Connect an Everruns agent to a Discord server channel using a bot and the Discord Gateway.
appliesTo: [platform, cloud]
---

Give an agent a Discord bot. People mention the bot in a configured channel,
and the agent answers there. Everruns connects outward; no public callback URL
is needed.

## Connect a bot

1. Create an application and bot in the [Discord Developer Portal](https://discord.com/developers/applications).
2. Install it in your server with **View Channels**, **Send Messages** and
   **Read Message History**. For a thread, also grant **Send Messages in Threads**.
   Use a separate bot for each agent.
3. Enable Discord's **Developer Mode** under **User Settings → Advanced** to copy
   the server, channel and bot user IDs.
4. In Everruns, open the agent's **Channels**, add **Discord**, and enter the
   application ID, server ID, bot user ID, channel ID, application public key and
   bot token. The application ID and key are under **General Information**;
   the token is on the application's **Bot** page.
5. Save and publish the channel. Mention the bot with a question.

```text
@Research agent Summarize the release notes and list the breaking changes.
```

The token is hidden after saving. Leave it blank when editing other settings
to preserve it. Unpublishing the channel or pausing the agent stops new requests
without deleting session history.

## Conversations and permissions

The configured native channel has one conversation. A native Discord thread
can be configured directly; child threads are not automatically included.
Mention the bot on each request, or reply to its message with Discord's mention
enabled. Bot messages are ignored.

Everruns requests ordinary guild and message Gateway intents. The privileged
**Message Content** intent is not required for mentions. Restrict the bot to
members allowed to use the agent's tools. Discord membership grants no access
to Everruns itself.

Replies are text messages, split when needed. Automatic mentions are disabled
so output cannot page everyone. Files, slash commands and approval buttons are
not supported by this channel; approvals remain in Everruns. Output recovery
preserves confirmed parts after a restart, but does not replay messages sent
while the bot was offline.
