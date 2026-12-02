---
title: One runaway session can no longer take the server down
description: Event reads page by size, Slack reply recovery reads only what it posts, and a turn stops after two hours or its model-call budget.
date: 2026-12-01
kind: fix
significance: minor
products: [platform, cloud]
surfaces: [api]
---

A turn that kept calling its model for four hours left about 400 MB of events in one Slack
session. When the server restarted, the job that recovers unsent Slack replies loaded that
whole history into memory, the server ran out of memory, and the next server repeated it.

Now nothing that reads a session holds more than a few megabytes of it at a time:

- Recovering an unsent reply reads only the events a reply is made of, starting at that
  turn's message, and gives up after five attempts or a day instead of retrying forever.
- Live streams, reconnect replay, forks and session moves read event pages bounded by size
  as well as count. The Agent API's event list can return a short page; keep paging while
  `has_more` is true.
- A turn ends after two hours, and every model call counts against the Agent's
  `max_iterations`, including the extra calls a single step can make.
