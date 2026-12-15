---
title: Shard snapshot installs preserve live reads on disk failure
description: A failed local snapshot write no longer exposes state that a shard would lose on restart, and session change waits use the applied log index.
date: 2026-12-04
kind: fix
significance: minor
products: [platform]
release: "0.54.0"
surfaces: [api]
links:
  docs: [/agentd/operations/]
---

When a shard installed a snapshot, it could expose the new state before saving
it locally. If the disk write failed, readers could see state the node would
lose on restart. The shard now saves the snapshot before making it visible.

Session change waits also use the exact applied log index after a snapshot or
a batch of entries. This prevents waits from expecting an index the shard has
not applied yet.

See the [agentd operations guide](/agentd/operations/) for shard management.
