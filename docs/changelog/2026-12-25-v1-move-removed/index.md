---
title: "Installs still on data plane v1 upgrade through 0.55"
description: "The automatic move from data plane v1 and the dataplane move commands are gone after 0.55; an install with organizations on v1 runs 0.55 first to move them."
date: 2026-12-25
kind: breaking
significance: minor
products: [platform]
surfaces: [cli]
links:
  docs: [/agentd/operations/]
---

Everruns 0.55 moves every organization and session still on data plane v1
onto agentd by itself. Later versions drop that move: the server's v1
retirement job and the `everruns-server dataplane move`, `move-orgs`,
`check-orgs` and `settle-moved` commands are removed.

If your install still has organizations on v1, upgrade to 0.55 first and
wait until the server logs `v1 session moved` for each session, then upgrade
further. A later version leaves an organization with v1 sessions where it is:
its records stay readable, and new sessions are not placed on agentd. See
[moving from data plane v1](/agentd/operations/#moving-from-data-plane-v1).

Before, an operator could move what was left by hand:

```bash
everruns-server dataplane move-orgs <data_plane_id> all-v1
```

After, that command is gone: run 0.55, which moves them on its own, before
upgrading past it.
