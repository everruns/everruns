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

The data plane stored each message of a model call's prompt, and each batch of
its record feed, as its own object. On our own install those were 96% of 1.6
million objects, and S3 charges for every write.

A model call now writes at most one object for its prompt, and the feed is
archived once a minute. Readers don't wait for that: [`/v1/stream`](/agentd/api/)
takes the newest records straight from the shard, and a reader that has caught
up no longer lists the bucket. Batches that point to session events
(`stream_events`) are still stored at once.

Older objects keep working. To join them, count first and then run; the
originals stay until you ask to delete them. Read more in
[Operations](/agentd/operations/).

```bash
agentd repack --store s3://bucket/prefix --dry-run
agentd repack --store s3://bucket/prefix
```
