# Data plane v2

* [Runtime module layout](module-layout.md) - Subsystem ownership and public import compatibility.
* [Data plane v2: shards](design.md) - Shard-native execution for 75 000 agents: control plane, data plane v1 and Raft shards with S3.
* [agentd namespaces and the public controller API](namespaces.md) - agentd as a runtime with one boundary, the namespace; what a controller pushes and pulls.
* [Control plane and data plane protocol](cp-dp-protocol.md) - Config stream, org admin, feed, spend allowances and org tokens over HTTPS and JSON.
* [Standalone session lifecycle and feed history custody](standalone-lifecycle.md) - Record updates, permanent deleted identifiers, and private retained history.
* [Immutable feed event custody](event-custody.md) - Original-position history escrow across restore, moves, deletion and asynchronous processing.
* [Segment packs](segment-packs.md) - One object per store pass for every session's history segments on a shard, swept once no restore point names it.
* [Data plane v2 file system](fs.md) - Workspaces as versioned trees in the shard with contents in S3.
* [Platform sessions on the Everruns Engine](platform-on-engine.md) - Running every platform feature under Engine hosting.
* [Operating data plane v2 shards](operations.md) - Inspecting a fleet, the per-shard SLO gauges, and runbooks for a lost leader, a stuck move and a drain.
* [What data plane v2 guarantees](guarantees.md) - Writes, reads, side effects, spend and restores per failure, and what is not promised.
* [How data plane v2 is tested](testing.md) - The layers that check each guarantee today, the rules tests follow, and the open gaps.
* [Full-org workflow checks on data plane v2](e2e-workflows.md) - The nightly check that a real org's everyday workflows work on v2 end to end with a real model.
* [Data plane v2 protocol models](models.md) - TLA+ models of moves, spend grants and the feed, each with a bug configuration that must keep failing.
* [All-in-one mode](all-in-one.md) - Everruns as one process on one port: what runs in it, what it leaves out, and its limits.
* [Retiring data plane v1](v1-retirement.md) - How the worker data plane is removed: what held first, how installs still on v1 move on their own, the order, and what stays.

* [Committed shard event batches](event-batches.md) - Actual commit sequences, bounded epoch retry receipts and rolling-format compatibility.

* [Mutable projections](mutable-projections.md) - Causal resource and lease mirrors across retries, moves and restores.
* [Schedule quota](schedule-quota.md) - Atomic organization capacity across session shards and recovery.

* [Archived snapshot readers](archived-restore.md) - Verified streaming restore input, byte-preserving seed, and remaining memory and transport qualification limits.
* [Replay reference custody](replay-reference-custody.md) - Bounded typed manifests and the durable custody, mixed-writer and reclamation gates before sparse archives.
