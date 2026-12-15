---
title: GitHub events can land in the Agent's Slack conversation
description: A GitHub trigger can now run in a conversation of the Agent's Slack channel, so schedules, events and people all reach one session instead of many.
date: 2026-12-07
kind: improvement
significance: minor
products: [platform]
surfaces: [api, cli]
links:
  docs: [/features/agent-triggers/#run-in-a-slack-conversation]
release: "0.55.0"
---

A coordinator agent woken by GitHub used to get a fresh session per event, or
per branch. Two failures about the same problem arrived in two sessions that
could not see each other, and each started its own work.

A GitHub trigger can now [run in a conversation](/features/agent-triggers/#run-in-a-slack-conversation)
of the Agent's Slack channel, like a schedule already could. Point the triggers and the channel at one
conversation and every event, scheduled run and message lands in one session.
An event that arrives while the Agent is busy becomes its next message there.

```bash
everruns agents triggers update --agent-id agent_01h9 --trigger-id trg_01h9 \
  --target-channel-id appchan_01h9 --target-binding-key slack:channel:C0123456789
```
