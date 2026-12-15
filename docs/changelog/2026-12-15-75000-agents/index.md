---
title: 75,000 agents at once, with zero errors
description: The 75k gate held 74,790 agents on three agentd shards through a node and executor kill, with zero errors and $0.000036 per agent-hour.
date: 2026-12-15
kind: improvement
significance: major
products: [platform]
surfaces: [operations]
links:
  docs: [/agentd/operations/]
release: "0.55.0"
---

The milestone we set for [agentd](/agentd/) is done. The 75k gate ran on EKS
with three shards of about 25,000 sessions each:

| Measure | Result |
| --- | --- |
| Agents at once | 74,790 (peak 82,271 sessions) |
| Turns | 598,320 |
| Errors, restarts, out-of-memory kills | 0 |
| Shard memory | 162 MB per 1,000 sessions |
| Compute and storage | $0.000036 per agent-hour |

Midway through, the run killed a shard node and a quarter of the executors,
and every session finished. Five gate runs in a row passed every check, and every organization on the
managed demo now runs on agentd. The record and its checks are in the
repository ([how agentd is tested](/agentd/operations/#how-it-is-tested)):

```bash
verifiers/agents-75k/verify --quick
```
