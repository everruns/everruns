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

New native local primary namespaces can space compressed full archives independently
of local Raft checkpoints. Continuous shipped WAL keeps the points between archives
restorable, while reference custody protects packs, workspace objects and multipart
state until their recovery roots expire.

Native profiles accept `--archive-encoding zstd` with their managed writer;
`plain` is refused.

Native feed archives use checked immutable publication, so control-plane updates
continue after held feed records flush to the archive. Event pointers retain their
existing custody proofs through replay and recovery. Recovery images must include
the reader for catalogue-selected `native1` feed archives; inherited JSON feed
archives remain readable.

Select the profile explicitly, for example:

```bash
agentd node --topology /etc/agentd/topology.json --shard 0 --node 1 \
  --data /var/lib/agentd/node1 \
  --store 'native-v1+file:///var/lib/agentd/primary-v1?archive_every_secs=3600'
```

The primary namespace must be new, the node directory private, and all writers must
share the qualified local filesystem and native profile. Ordinary stores keep their
format and cadence by default. Existing local stores can separately opt into
[compressed full archives](/agentd/operations/#compress-archives-without-changing-a-legacy-store)
with `everruns-server all-in-one --archive-encoding zstd`,
without changing their namespace, archive cadence or restore window. Recovery and
rollback images must contain the compressed-archive reader. This does not migrate existing data or activate a production
configuration. Read the [native local archive prerequisites and recovery boundary](/agentd/operations/#native-local-archive-profile)
before choosing an archive period.
