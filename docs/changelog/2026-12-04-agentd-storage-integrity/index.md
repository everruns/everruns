---
title: agentd rejects corrupt committed data
description: Shard recovery refuses a torn committed log record, blob reads verify their SHA-256 names, and session snapshots keep platform settings.
date: 2026-12-04
kind: fix
significance: notable
products: [platform]
release: "0.54.0"
surfaces: [operations, api]
links:
  docs: [/agentd/operations/]
---

agentd now refuses to open a shard log whose active tail lost a committed
record. It also verifies content-addressed file blobs on read instead of
returning corrupt bytes. Session snapshots preserve task push configurations,
charge tracking, and control-plane server mappings; multipart command
timestamps continue to advance shard time.

If a node reports committed-log corruption, recover it from a healthy replica
or restore point rather than removing its log files. See
[Data plane (agentd)](/agentd/operations/) for durability and recovery guidance.
