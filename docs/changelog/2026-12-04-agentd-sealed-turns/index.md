---
title: Sealed turns now end agentd waits
description: Agentd reports a sealed turn as failed to waiting message sends and the control plane, and closes its live stream deltas.
date: 2026-12-04
kind: fix
significance: minor
products: [platform]
release: "0.54.0"
surfaces: [api]
links:
  docs: [/reference/agentd-api/]
---

When an agentd turn was sealed after exhausting its work budget or making no
progress, a message sent with `wait=true` could wait until its timeout and the
control plane could keep showing the session as idle. Agentd now returns a
failed outcome with the seal reason and reports the failure in its session
feed. Streams stop forwarding live deltas for the ended turn, and cancel sees
no running turn after a seal.

See the [agentd API reference](/reference/agentd-api/) for message waits.
