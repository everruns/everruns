---
title: agentd reads its own cgroup memory limit
description: agentd measures memory pressure against the tightest limit in its own cgroup v2 hierarchy and reports resident memory using the host's page size.
date: 2026-12-05
kind: fix
significance: notable
products: [platform]
release: "0.54.0"
surfaces: [operations]
links:
  docs: [/agentd/operations/]
---

agentd now reads the tightest cgroup v2 memory limit on the process's own
hierarchy for pressure decisions and node usage. This keeps a nested
container's limit visible even when the cgroup root has a different limit.
Resident memory accounting also uses the host's actual page size.
See [Data plane (agentd)](/agentd/operations/) for memory pressure controls.
