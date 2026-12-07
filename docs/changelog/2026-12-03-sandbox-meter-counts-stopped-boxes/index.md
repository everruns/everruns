---
title: Sandbox running time stops when the provider stops the box
description: Everruns now records a Sandbox as paused when Daytona or another provider stopped it first, so the running-time meter no longer counts weeks of stopped boxes.
date: 2026-12-03
kind: fix
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
cloud: 2026-12-04
links:
  docs: [/features/sandbox-templates/]
---

A $27 Daytona bill appeared as about $600 of sandbox time: Daytona stopped
boxes first, while Everruns kept recording them as running for weeks.

Everruns now pauses idle sandboxes itself. Daytona's auto-stop acts 15 minutes
past **Idle after**, and status checks close records the provider stopped or
lost. See [Idle and retention](/features/sandbox-templates/#idle-and-retention).

## Update 2026-12-03

Closing an old record no longer prices its full stale interval. Provider-stop
observations and data-plane move closures leave unverified runtime unpriced.
Audit-preserving corrections withdraw earlier estimates and reverse their
applicable budget debits. Provider charges and configured limits stay intact.

Agent Stats shows **Recorded cost** by source, preserves unknown components,
and labels session lifetime as including idle time. Shared organization charges
and unreported costs stay excluded; this is not a complete provider bill.

![Agent Stats shows recorded costs and pricing confidence](./cost-scope@2x.png)
