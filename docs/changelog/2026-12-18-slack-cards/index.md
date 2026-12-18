---
title: Slack agents answer in the right thread and report in cards
description: Every Slack agent gets a slack-cards skill for reports and decisions, and a post no longer lands under another person's question.
date: 2026-12-18
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/capabilities/slack/#cards, /capabilities/slack/#how-the-agent-replies]
---

Agents with Slack now get a `slack-cards` skill that shows how to write a report, a count or a decision as one [card](/capabilities/slack/#cards): facts, tables, status badges and buttons drawn as native Slack blocks. Point an agent at it once:

```markdown
For any report, count or summary, use the slack-cards skill.
```

Replies also stay where they belong. When a message from another thread arrives mid-turn, the agent [must name the thread it answers](/capabilities/slack/#how-the-agent-replies) instead of posting under the newest one, and a wake-up after finished work answers in its thread instead of top-level. A report that comes due while the agent is busy in a thread can still go to the top of the channel: the agent sends it with `reply_to: "channel"`.
