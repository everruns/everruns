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

Fields follow the same naming. An agent's `service_virtual_user_id` is now
`identity_id`, and so is a session's `virtual_user_id` (CLI flag
`--identity-id`). The runtime-auth token
response and a simulated eval user carry `actor_id`. Requests still accept
the old field names, but responses only use the new ones:

```json
{
  "access_token": "eyJhbGciOi…",
  "token_type": "Bearer",
  "expires_in": 900,
  "actor_id": "identity_01933b5a000070008000000000000001"
}
```

Enum values changed too: principal `kind`, credential `scope` and
change-history `entity_kind` say `actor` where they said `virtual_user`, and
the permissions are `org:actors:view`, `org:actors:manage` and
`org:actors:dangerous`. `everruns sessions create` takes `--identity`.
Self-hosted installs rename the database tables and stored values in one
migration on upgrade.

See [Concepts](/getting-started/concepts/#everruns-user-and-actor).
