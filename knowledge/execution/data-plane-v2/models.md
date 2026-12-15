---
type: Specification
title: Data plane v2 protocol models
description: TLA+ models of the shard protocols that are easiest to get wrong, each with a safe configuration that must pass and a bug configuration that must keep failing.
tags:
  - execution
  - data-plane-v2
  - testing
  - tla
---

# Data plane v2 protocol models

Part of [design.md](design.md), plan step 0. The models live in
[`tests/models/data-plane-v2/`](../../../tests/models/data-plane-v2/) and
[`scripts/check-tla-models.sh`](../../../scripts/check-tla-models.sh) runs
them with TLC (pinned release, checksum verified); the `Protocol models`
workflow runs it on every change to them.

Each model is small on purpose: three shards, a handful of generations,
grants or entries. Messages are never removed from the network set, so every
message can arrive late and more than once. Each model also has a **bug
configuration** that switches off one rule of the protocol. It reproduces a
real flaw (in funout or in an earlier draft of this design) and must keep
failing: a bug configuration that starts passing means the model no longer
checks what it claims to.

| Model | Safe configuration checks | Bug configuration reproduces |
| --- | --- | --- |
| `Moves` | At most one shard can run a unit; a live copy is the one the directory points at; the directory's generation never goes backwards. Includes abandoned moves and dropping stale prepared copies. | funout at `8ce744b` (`Import` accepts any unit it doesn't hold and runs it, `Place` overwrites, `Forward` is unconditional): a delayed import revives a stale copy, two live owners. |
| `Grants` | Providers never bill more than the org's balance; the ledger never authorizes more; a closed grant's settled usage is everything spent from it. Includes unresolved operations, delayed and duplicated settlements, and a lost shard. | A grant released on expiry at the usage heard so far: real spend passes the balance (the "$100 grant, $160 spent" case). |
| `Feed` | The control plane stores exactly the log's records, in order, each once, through delayed, duplicated and reordered batches. | Records keyed by Raft index alone: the second record of a batched entry is silently skipped. |
| `Durability` | A shard rebuilt after losing two of its three zones has every write that had to survive and was answered (a tool call's start, a session's create, a move step): answered once every voter held it or the bucket did, rebuilt from the bucket plus the disk that is left (2026-11-22, with the 10 s shipping interval). Since 2026-11-25 the implementation answers only once the bucket holds it, one of the two ways the model allows, so a rebuild from the bucket alone keeps it too. | Two: answered on a plain quorum commit (the two zones that held it go, the third lagged); a rebuild from the bucket alone (every voter held it, nothing shipped yet). |
| `Epochs` | The journal takes writes from one epoch at a time and never from an older one; the poison guard seals a turn only after K holder deaths without accepted progress, and never allows more. Includes executors restarting under the same name and a proposer clock that moves back. | Three: writes fenced by holder name (a restarted executor's earlier incarnation writes behind the new epoch: the journal goes backwards); the guard ignoring progress (core before the fix: a turn that advances in every epoch is sealed); progress accepted from any epoch (a late report keeps a dying turn alive past K). |

## What the models changed in the design

Writing `Moves` found a hole in the first version of placement generations:
the destination's imported copy and the source's departing copy were one
"frozen" state, so a late duplicate activation could wake a copy that had
already started leaving. The design now has distinct **prepared** and
**leaving** states, activation only from prepared, and an abandoned move
that takes the unit back through the directory at a higher generation.

## What the models missed

The protocol simulation (`crates/agentd/tests/protocol_simulation.rs`) runs
the real state machine under the same faults and found three move bugs
`Moves` could not, because the model has no freeze or thaw commands of its
own and no epoch inside a move: a late freeze retargeting a committed move,
a late thaw of an earlier freeze, and a write from an epoch that looked
expired to the driver landing after the copy. The model starts a move at
"leaving"; the code has to get there safely, which is now the simulation's
job. A model change worth making when `Moves` is next touched: freeze and
thaw as separate, delayable messages, and an epoch that the move revokes.

## The same invariants on the code

The models check the design; nothing tied them to the code until
[`crates/agentd/tests/protocol_model.rs`](../../../crates/agentd/tests/protocol_model.rs)
(2026-12-08). It runs the real `ShardState::apply` under
[Stateright](https://docs.rs/stateright), a model checker in Rust, and walks
every interleaving within small bounds: two shards and a directory, one
session, one or two executors, and a budget per fault (duplicated and late
messages, lost replies, executor and driver deaths, a proposer clock half a
lease behind). The move drivers run the node's own rules
(`everruns_agentd::moves`). In every state it checks the `Moves`, `Epochs`
and `Grants` invariants plus one the models leave to the code: every write
an executor saw acknowledged is still held by some copy of the session or a
copy in flight.

It is the exhaustive counterpart of the protocol simulation, which samples
one random interleaving per seed. Four focused checks (moves alone, a move
under a writer, epochs and grants in one shard, a move holding spend) walk
about 600,000 distinct states in about 30 seconds on four cores in an
optimized build. A debug build is about eight times slower, so the target is
left out of `cargo test`;
[`scripts/agentd/check-protocol-model.sh`](../../../scripts/agentd/check-protocol-model.sh)
runs it in the `Protocol models` workflow on changes to the state machine
and weekly.

Like a model's bug configuration, each patch in
[`protocol_model_bugs/`](../../../crates/agentd/tests/protocol_model_bugs/)
undoes one rule and must keep failing. They are the three move bugs the
simulation found; the checks find each again within seconds, with a path of
14 to 18 steps:

| Patch | Rule it undoes | Reported |
| --- | --- | --- |
| `late-freeze-retargets` | A running move is never retargeted (`Freeze`) | one owner: live in both shards |
| `late-thaw` | A thaw without a generation must name the freeze's target (`Thaw`) | one owner: live in both shards |
| `revoke-on-driver-clock` | The move ends the epoch through the log before copying (`Revoke`) | lost acknowledged write |

What it does not cover: Raft below the state machine (`raft_simulation.rs`),
task scheduling, disks and the object store (`Durability` stays TLA+ only),
the feed to the control plane (`Feed`), and anything beyond its bounds. As
with TLC, a pass means no counterexample within the bounds, not a proof for
every size. States are compared by their canonical JSON, so the check is
only as fine as what `ShardState` serializes.

## Next models

`Epochs` came with plan step 5. It records one accepted limit: an epoch
that dies after its second step but before its progress report lands
counts as a death without progress, a window of one round trip.

Plan step 0 also names turn revision retention and recovery incarnations;
step 1 adds the committed event batch (a move while a batch is pending, an
executor killed before commit). Each is written before the code it covers.
