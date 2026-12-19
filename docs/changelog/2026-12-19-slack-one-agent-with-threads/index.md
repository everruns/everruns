---
title: A Slack channel gets one agent that hands work to threads
description: New Slack channels are coordinated. One agent hears the channel, starts a thread per piece of work, and each thread answers where people asked.
date: 2026-12-19
kind: feature
significance: notable
products: [platform, cloud]
surfaces: [agent, ui, api]
links:
  docs: [/capabilities/slack/#one-agent-with-threads, /how-to/publish-to-slack/]
---

Two people ask an agent for two things in two Slack threads. Before, a channel-wide session could take both in one turn and answer one person under the other's question. In a [coordinated](/capabilities/slack/#one-agent-with-threads) channel, one coordinator hears the channel and starts a [thread](/capabilities/threads/) for each piece of work. That thread answers where it was asked.

Later messages in a Slack thread go to the work they continue, picked by your organization's decision model. When it is unsure, the coordinator takes the message. Each session also gets the conversation lines it missed.

[New Slack channels](/how-to/publish-to-slack/) start coordinated, and the agent gets Threads and Agent memory if it lacks them. Existing channels can switch in **Conversation behavior**, or in the channel config:

```json
{
  "session_strategy": "coordinated"
}
```
