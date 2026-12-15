---
title: Slack agents report back when the work is done
description: An Explicit Agent's report after a thread finishes or a wake-up now reaches Slack, and reply_to answers the person in the thread where they asked.
date: 2026-12-08
kind: fix
significance: minor
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/capabilities/slack/#how-the-agent-replies, /features/explicit-communication/#the-two-tools]
release: "0.55.0"
---

Ask a Slack agent to clean something up, and it says "on it". Twenty minutes
later its thread finishes and the agent writes "done"... and before this fix,
that message never left Everruns. `send_message` said it was sent, but a turn
started by a wake-up had no Slack message to answer.

Now a turn Everruns started itself (a finished thread, a wake-up, a trigger)
[speaks to the session's conversation](/capabilities/slack/#how-the-agent-replies),
the way a scheduled run already did. `send_message` also takes an optional
[`reply_to`](/features/explicit-communication/#the-two-tools): the `timestamp`
of the person's earlier message, so the outcome lands in the thread where they
asked. Only a timestamp from the session's own verified Slack messages counts.

Every Explicit Agent's prompt also gets a standing rule: say you are on it, and
say when it is done. A button press counts as a request too.
