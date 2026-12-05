---
title: agentd reads its own cgroup memory limit
description: Memory pressure and node usage use the process's cgroup hierarchy, and RSS uses the host page size.
date: 2026-12-05
kind: fix
significance: notable
products: [platform]
surfaces: [operations]
links:
  docs: [/sre/agentd/]
---

agentd now reads the tightest cgroup v2 memory limit on the process's own
hierarchy for pressure decisions and node usage. This keeps a nested
container's limit visible even when the cgroup root has a different limit.
Resident memory accounting also uses the host's actual page size.
