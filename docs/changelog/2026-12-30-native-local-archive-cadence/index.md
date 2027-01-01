---
title: Space compressed archives apart from Raft checkpoints
description: A versioned native local store profile separates compressed full archives from Raft checkpoints while retaining continuous WAL and recovery references.
date: 2026-12-30
kind: feature
significance: notable
products: [platform]
surfaces: [operations, code]
links:
  docs: [/agentd/operations/#native-local-archive-profile, /agentd/operations/#compress-archives-without-changing-a-legacy-store]
  prs: [everruns/everruns#6245]
---

Native local stores separate compressed full archives from Raft checkpoints.
Continuous shipped WAL preserves points between archives; reference custody protects
packs, workspace objects and multipart state until their recovery roots expire.

Native feed archives publish immutably after checking custody. Control-plane
updates continue after held records flush. Recovery images need the reader for
catalogue-selected `native1` archives; inherited JSON archives remain readable.

Select the native profile explicitly on a qualified local filesystem with private
node directories and compatible writers. Native archives require Zstd. Read the
[native prerequisites and recovery boundary](/agentd/operations/#native-local-archive-profile)
before choosing an archive period.

```bash
agentd node --topology /etc/agentd/topology.json --shard 0 --node 1 \
  --data /var/lib/agentd/node1 \
  --store 'native-v1+file:///var/lib/agentd/primary-v1?archive_every_secs=3600'
```

Ordinary stores retain their defaults. Existing legacy stores can separately enable
[compressed full archives](/agentd/operations/#compress-archives-without-changing-a-legacy-store)
without changing their namespace, cadence or restore window. Recovery and rollback
images must support compression. This change neither migrates data nor activates
production configuration.
