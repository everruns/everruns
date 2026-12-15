---
title: Explicit agents get one reminder when an answer stays in notes
description: An explicit agent that answers a person only in its private notes is now reminded once to send it, instead of leaving a "finished without a reply" notice.
date: 2026-12-05
kind: fix
significance: notable
products: [platform, cloud, framework]
release: "0.54.0"
surfaces: [ui, agent]
links:
  docs: [/features/explicit-communication/]
---

A housekeeping agent in Slack worked out a full answer to a question, wrote it
in its notes and ended the turn. Notes are private for an explicit agent, so the
thread showed only "The agent finished without a reply".

Now, when a person's message gets an answer only in notes, Everruns tells the
agent that nothing was sent and gives it one more step to call `send_message`
or `no_reply`. Scheduled wake-ups and thread results can still end quietly. If
the agent sends nothing after the reminder, the notice appears as before. See
[Explicit Communication](/features/explicit-communication/).
