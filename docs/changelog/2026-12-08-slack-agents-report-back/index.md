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
---

Ask a Slack agent to clean something up, and it says "on it". Twenty minutes
later its thread finishes, the agent wakes up, writes "done"... and before this
fix, that message never left Everruns. `send_message` said it was sent, but a
turn started by a wake-up had no Slack message to answer, so nothing reached
the channel.

Now a turn Everruns started itself (a finished thread, a wake-up, a trigger)
speaks to the session's conversation, the way a scheduled run already did. And
`send_message` takes an optional `reply_to`: the `timestamp` of the person's
earlier message, so the outcome lands in the thread where they asked rather
than wherever the session last talked. Everruns only accepts a timestamp one of
the session's own verified Slack messages carried.

Every Explicit Agent's "How you talk" prompt also gets a standing rule: say you
are on it, and say when it is done. A button press counts as a request too.
