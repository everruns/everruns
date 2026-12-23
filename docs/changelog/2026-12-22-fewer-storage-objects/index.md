---
title: The data plane writes far fewer objects to storage
description: Prompt parts of one model call now share an object, and feed batches are archived once a minute. agentd repack joins what older versions left behind.
date: 2026-12-22
kind: improvement
significance: minor
products: [platform]
surfaces: [operations, cli]
links:
  docs: [/agentd/operations/]
---

The data plane used to store each message of a model call's prompt, and each
batch of its record feed, as an object of its own. On our own install those two
kinds were 96% of 1.6 million objects, most of them under 6 KB, and an S3
store charges for every one it writes.

A model call now writes at most one object for its prompt, and feed batches are
archived together once a minute. The control plane still receives them within
a second.

Objects from earlier versions keep working as they are. To join them, count
first and then run; the originals stay until you ask to delete them. Read more in
[Operations](/agentd/operations/).

```bash
agentd repack --store s3://bucket/prefix --dry-run
agentd repack --store s3://bucket/prefix
```
