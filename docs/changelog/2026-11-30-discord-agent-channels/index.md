---
title: Agents can answer mentions in Discord channels
description: Connect an agent to a Discord bot, mention it in a server channel, and receive replies with shared conversation history and durable output recovery.
date: 2026-11-30
kind: feature
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
links:
  docs: [/integrations/discord/]
---

![Everruns plus Discord](./integration@2x.png)

Agents can now answer people in [Discord](/integrations/discord/). Add a Discord
channel to an agent, enter the bot's credentials and server/channel IDs, and
publish it. Everruns connects through Discord's Gateway; no public callback
URL is required.

```text
@Research agent Summarize the release notes and list the breaking changes.
```

Requests in the configured channel reuse their conversation. Replies split
within Discord's text limits and disable automatic mentions. The shared host
preserves accepted message parts across interrupted delivery. Bot tokens stay
hidden after saving and are retained when editing other settings.

![Configure a Discord bot channel in Everruns](./discord-setup@2x.png)
