---
title: "Virtual users are now actors in the API and CLI"
description: "People who use agents are called actors: the API moves to /v1/platform/actors, the CLI to everruns actors, and the list shows people only."
date: 2026-12-09
kind: breaking
significance: minor
products: [platform, cloud, cli]
surfaces: [api, cli]
links:
  docs: [/getting-started/concepts/]
---

People who use agents are now called **actors**. The management API moves from
`/v1/platform/virtual-users` to `/v1/platform/actors`, the runtime routes from
`/v1/virtual-users/me` to `/v1/actors/me`, and the CLI group from
`everruns virtual-users` to `everruns actors`:

```bash
everruns actors list --search alex
everruns actors get identity_01h9
```

IDs keep their `identity_` prefix, so stored links still resolve. The list
now shows people only. Agents' own identities stay reachable by id and with
`--usage service`, and an agent key's application identity is never listed.
The console keeps its **Virtual users** page until its redesign.

See [Concepts](/getting-started/concepts/#everruns-user-and-actor).
