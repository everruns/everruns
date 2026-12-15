---
title: "Virtual users are now actors in the API and CLI"
description: "People who use agents are called actors: the API moves to /v1/platform/actors, the CLI to everruns actors, fields to actor_id and identity_id."
date: 2026-12-09
kind: breaking
significance: minor
products: [platform, cloud, cli]
surfaces: [api, cli]
links:
  docs: [/getting-started/concepts/]
release: "0.55.0"
---

People who use agents are now called **actors**. The management API moves from
`/v1/platform/virtual-users` to `/v1/platform/actors`, the runtime routes from
`/v1/virtual-users/me` to `/v1/actors/me`, and the CLI group from
`everruns virtual-users` to `everruns actors`:

```bash
everruns actors list --search alex
everruns actors get identity_01h9
```

IDs keep their `identity_` prefix. The list now shows people only; agents'
own identities stay reachable by id and with `--usage service`.

An agent's `service_virtual_user_id` and a session's `virtual_user_id` are
now `identity_id`; the runtime-auth token and simulated eval users carry
`actor_id`. Requests still accept the old names:

```json
{
  "access_token": "eyJhbGciOi…",
  "token_type": "Bearer",
  "expires_in": 900,
  "actor_id": "identity_01933b5a000070008000000000000001"
}
```

Enum values and permissions say `actor` (`org:actors:manage`), and
self-hosted installs rename the database on upgrade. Agent identities hang
off the `organization` principal (was `system`), not their creator, who is
now the actor's `created_by`.

See [Concepts](/getting-started/concepts/#everruns-user-and-actor).
