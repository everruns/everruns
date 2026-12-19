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

Two people ask an agent for two different things in two Slack threads. Before, a channel-wide session took both in one turn and could answer one person under the other's question. In a [coordinated](/capabilities/slack/#one-agent-with-threads) channel, one coordinator hears the channel and starts a [thread](/capabilities/threads/) for each piece of work. The thread answers in the Slack thread where it was asked, and the next message there goes straight to it.

A message in a Slack thread that already has work in it goes to the thread it continues, chosen by your organization's decision model. When the model is unsure, or the message starts something new, the coordinator takes it. The receiving session also gets the lines of that conversation it missed, and the coordinator gets a quiet note of what its threads took, so nobody has to repeat themselves.

New Slack channels start as **One Agent, With Threads**, and the agent gets Threads and Agent memory if it lacks them. Existing channels keep their session strategy; switch one in the channel's **Conversation behavior** settings.
