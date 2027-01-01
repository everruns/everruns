---
title: Guarantees & Operations
description: What agentd promises about committed writes and tool side effects, failure costs for 1-node vs 3-node shards, Prometheus metrics, and point-in-time restore.
sidebar:
  label: Guarantees & Operations
---

This page covers what `agentd` guarantees about your sessions and data, what
each failure mode costs, how to monitor a cluster with Prometheus, and how to
run point-in-time restores.

One container image (`ghcr.io/everruns/agentd`) runs every role:

| Role | Does | Keeps state |
| --- | --- | --- |
| Cell node (`shard`) | Owns a slice of sessions: messages, events, workspace files, and SQLite databases. Each cell is 1 node locally, or 3 nodes replicating via Raft in HA. *(Called `shard` in CLI flags and Prometheus metrics.)* | Its local data directory (`/data`) and object storage (S3) |
| Executor | Runs turns: calls models and tools, committing each step back to the session's cell. | None; another executor picks up the turn if it stops |
| Gateway / Edge | Serves the HTTP API and `/v1/stream` (standalone `--install`) or routes Platform requests to each session's cell (`edge`). | None |
| File service (`fsd`) | Serves `/v1/fsd/`, which sandboxes mount session files from (see [File service (fsd)](/agentd/fsd/)). `agentd serve` and install gateways run it in process. | None; contents go to the object store and the cell records each change |

For standalone setup, see [Quickstart](/agentd/quickstart/) and
[Production & HA](/agentd/production/). For running `agentd` inside the
Platform, see [Docker Compose](/getting-started/docker-compose/#data-plane),
[Kubernetes](/getting-started/kubernetes/#the-data-plane), and
[Environment Variables](/sre/environment-variables/#data-plane-v2).

## What agentd promises

When `agentd` answers a call (a message sent, a session created, a file
written), the write is **committed**: written and fsynced to disk on the
shard's node, or on two of its three nodes. `agentd` never answers before that,
and nobody (a stream, a listing, or the API) ever sees an uncommitted write.

After commit, the shard copies its log to the **object store** (S3, an
S3-compatible store, or a directory) every 10 seconds. The object store is the
disaster copy used to rebuild a shard when all disks are lost and to serve
point-in-time restores.

A node that finds a corrupt committed record in its local log refuses to start
from that log rather than silently dropping an acknowledged write. Recover it
from a healthy replica or a restore point; do not remove its log files to force
startup. File blobs are verified against their SHA-256 names on read, and a
mismatch fails the read.

What a failure costs depends on shard replication and where the object store
lives:

| Failure | One-node shard | Three-node shard |
| --- | --- | --- |
| `agentd` restarts or crashes | Nothing lost | Nothing lost; another node takes over within seconds |
| One node's disk is lost | Last 10 seconds of writes, at most 30 | Nothing lost |
| Two nodes' disks are lost | | Usually nothing: the third node's disk holds what it received |
| Every disk of the shard is lost | Last 10 seconds of writes, at most 30 | Last 10 seconds of writes, at most 30 |
| The object store is on the lost disk or machine | Everything | Everything |

The 30-second bound is enforced: a shard whose object-store shipping falls more
than 30 seconds behind stops accepting new turns until it catches up.

Three writes are never in that 10-to-30-second window, because losing them
would break session invariants or duplicate side effects: a session's creation,
every step of a session move between shards, and the `tool.started` record of a
tool call that must not run twice. `agentd` answers these **ship-first** writes
only once the object store holds them. Consequently:

- **A tool call that must run at most once never runs twice**, through any
  failure that leaves one disk or the object store. If the call's outcome was
  lost, the agent is told the outcome is unknown; the call is not replayed on
  its own. Each call carries a stable idempotency key across attempts (see
  [Durable execution](/explanation/durable-execution/#guarantees)).
- **A session is never lost from the directory** that locates its shard.

What else holds:

- **One writer per session.** An executor that lost its turn lease (stalled or
  session moved) cannot commit further writes to it.
- **Turns survive crashes.** A turn continues after its executor stops or its
  shard leader changes, directly from the session's log.
- **Streams have no gaps.** A session's event stream resumes from `since_id`
  with no gap and no duplicate across restarts and shard moves.
- **File and SQL reads are linearizable.** A read after a write sees the write,
  whichever replica answers.
- **Spend stays within balance.** With the control plane unreachable, running
  turns use their local allowance and then wait.
- **Overload is shed, not crashed into.** Near its memory limit a shard stops
  accepting new sessions (level 1), answers new messages with `429` and
  `Retry-After` (level 2), and at 95% stops starting new turns while running
  turns finish (level 3). At 98% a node cleanly restarts itself (exit code 75)
  only while every other voter is healthy and catching up is clear. An executor
  admits turns against free memory and hands off its newest turns at 95%.
- **Large payloads stay out of memory.** Messages, inputs, and event payloads
  over 256 KB live in the object store and are loaded on demand.

What `agentd` does **not** promise:

- That an already-visible normal write survives losing every disk of a shard:
  it may fall within the last 10 seconds (at most 30).
- That a tool declaring itself idempotent runs only once: after a crash it runs
  again and should forward its idempotency key so the repeat is harmless.
- Latency bounds. `agentd` reports its latency histograms via Prometheus but
  does not enforce a latency SLA.

## Choose a setup

- **Keep the object store off the shard's machine.** The Compose default,
  `file:///store` on a local volume, shares fate with the host. Set
  `AGENTD_STORE=s3://bucket/prefix` (with `AWS_*` credentials); on the Platform
  Helm chart, enabling [S3](/getting-started/kubernetes/#keep-files-in-s3)
  wires `storage.s3` automatically.
- **Run three shard nodes to survive a lost node or disk** with zero loss and
  zero downtime: `dataPlane.shard.nodes=3` in the Platform Helm chart or
  `agentd k8s up --ha` for standalone installs, spread across three zones.
- **Give shard nodes memory headroom.** Set container memory limits to roughly
  1.5× `AGENTD_MEMORY_BUDGET_MB` (`dataPlane.shard.memoryBudgetMb`) so
  snapshots have working room.
- **Verify a new object store before relying on it:**

  ```bash
  docker compose run --rm --no-deps agentd store-check
  ```

  `store-check` exercises the exact object-store semantics restores rely on
  under a temporary prefix it removes afterward, prints JSON, and exits
  non-zero on any failure.
- **Join small objects left by older versions.** Versions before 0.56 stored
  each part of a model call's prompt, and each feed batch, as its own object.
  New ones are stored together: one object per model call, and one a minute per
  shard for the feed (`AGENTD_FEED_ARCHIVE_SECS`; `0` stores each batch at
  once), plus one per batch that points to session events. A namespace's
  `stream_events` says which events those are. To join the old ones, look
  first and then run:

  ```bash
  agentd repack --store s3://bucket/prefix --dry-run
  agentd repack --store s3://bucket/prefix
  ```

  It runs beside a live shard and can be stopped and run again. A run makes
  about one `GET` per small object, which S3 charges for. The small objects
  stay until you run it with `--delete-originals`, which deletes each one only
  after its bytes were read back from the object that replaces it.

## Compress archives without changing a legacy store

`everruns-server all-in-one --archive-encoding zstd` (or
`AGENTD_ARCHIVE_ENCODING=zstd`) opts a supported local `file://` store into
compressed full archived snapshots. Omitting the option preserves the selected
store profile's default. Local Raft checkpoints, archived-snapshot cadence,
restore window, WAL, object keys and backup paths retain their existing rules.
This option does not migrate the store into the native custody profile.

Before activation, preserve a recovery image containing the compressed-archive
reader and qualify an isolated restore of its archives and referenced packs.
An older image that predates that reader cannot be used for rollback. Selecting
`plain` on a legacy store changes future writes only: already compressed archives
still need that reader. A native profile requires zstd and refuses explicit
`plain`. Remote stores and network filesystems are not qualified for this writer.
Compression reduces new archive bytes; it does not remove frozen migration copies
or immediately reclaim existing archives.

## Native local archive profile

For a **new native local primary namespace**, `agentd` can keep frequent local
Raft checkpoints while writing compressed full archives less often. Continuous
shipped WAL still supplies the points between archives. Ordinary `file://`,
memory and remote stores keep their existing archive format and cadence.

The opt-in URI is versioned. For example, after preparing a private local data
directory and a topology file for a new group:

```bash
agentd node --topology /etc/agentd/topology.json --shard 0 --node 1 \
  --data /var/lib/agentd/node1 \
  --store 'native-v1+file:///var/lib/agentd/primary-v1?archive_every_secs=3600'
```

`primary-v1` must be absent on first open, its parent must already exist, and
`node1` must be an owned private directory. Reopening requires the original
native metadata; opening never adopts or repairs an existing legacy namespace.
Omitting `archive_every_secs` keeps archive creation coupled to local checkpoints;
the native profile still compresses archives. Spacing must be shorter than the
configured restore window and between 15 minutes and 24 hours. Choose it from a
measured restore/replay objective, not an assumed compression ratio.

This profile requires one qualified local filesystem and cooperative processes
sharing its native locks and metadata. It is not a remote/NFS store or a
cross-machine lease. Every node, executor, writer and collector touching this
namespace must use the profile; exclude old processes and collectors from the
raw directory. Unknown root-bearing writes fail rather than bypassing custody.
A storage outage preserves references; an archive cannot conceal an unshipped
WAL range or let local purge race past primary recovery.

Recovery uses the `everruns_agentd::NativePrimary` control API, also routed by
`agentd restore` for a native URI. A native write requires an explicit
`--native-max-body-bytes` and `--native-expected-incarnation` from the measured,
frozen scratch/seed recovery plan and every
voter at a fresh absolute private cache. Read-only inspection does not grant
activation authority. `--at` can activate a historical point only within the
current source incarnation and committed protocol. The exact point and membership
are persisted with the rebuild intent: an interrupted retry cannot silently
switch to newest state or a different point. Restored content uses a new generation
at the current witnessed WAL frontier, with execution fences beyond those still
present in the source. The newest prefix must independently verify first, so a
missing final WAL range is not mistaken for a quiet interval.

Native copy/rebind, legacy import, cross-incarnation history and points before a
committed protocol change remain separate qualification gates; a legacy writer is
never used as a fallback. Refusal leaves the source paused for explicit inspection
or an unarmed abort. The handoff reports excluded old partial assemblies explicitly
and leaves old roots protected. This is storage metadata, not service readiness.

With the control API: stop every owner,
pause, inspect the exact primary prefix, prepare a durable generation, seed fresh
private caches and activate. Dropping a recovery handle leaves the durable pause
intact. Read status after an interrupted activation before doing anything else;
a handoff receipt is separate from process readiness. Existing legacy restore
commands do not migrate a native namespace or authorize an old image to write it.

Before relying on this profile for durable data, qualify independent backup/restore,
filesystem identity recovery, compatible recovery images, capacity and restart
behavior. Existing data also needs a separate verified migration; keep the original
source. This feature neither migrates data nor changes a running installation on
upgrade.

## Watch it

Each shard node and executor exposes Prometheus metrics at `/metrics`. Key
alerts:

| Metric | Meaning | Alert when |
| --- | --- | --- |
| `agentd_shard_slo_ship_lag_p99_seconds` | Age of the oldest write not yet in the object store | Above 15 s (at 30 s the shard stops taking new turns) |
| `agentd_shard_slo_admit_p99_seconds` | Time to commit an incoming message | Above 100 ms |
| `agentd_shard_slo_ship_first_p99_seconds` | Time to commit ship-first writes | Above 100 ms |
| `agentd_shard_overload_level` | `0` normal, `1` full, `2` shedding (429), `3` emergency | Sustained at 2 or higher: add memory or another shard |
| `agentd_memory_actions_total{action="restart"}` | Self-restarts at the memory limit (executors exit 75) | Any: memory budget is too tight for load |
| `agentd_memory_oom_kills_total` | Kernel OOM restarts | Any |
| `agentd_memory_bytes{source}` | Memory breakdown: `events`, `raft_log` (capped by `agentd_memory_cap_bytes`), `unaccounted`, `fragmentation` | `unaccounted` above 15% of limit |
| `agentd_shard_commit_stalled` | `1` while Raft writes cannot commit | Lasts minutes: quorum lost, partition, or disk stall |
| `agentd_shard_catching_up` | `1` while a replica replays log after restart | Lasts long: reduced fault tolerance until caught up |

Inspect live shards and sessions (read-only):

```bash
# Against a standalone install gateway
agentd inspect --url https://agentd.example.com --api-key "$AGENTD_API_KEY" shards
agentd inspect --url https://agentd.example.com --api-key "$AGENTD_API_KEY" session <session-id>

# Or inside Docker Compose
docker compose exec agentd /app/agentd inspect shards
docker compose exec agentd /app/agentd inspect session <session-id>
```

## Restore

The object store keeps every point in the last 7 days restorable
(`AGENTD_RESTORE_WINDOW_HOURS` changes the window). A restore rebuilds the
shard into empty data directories as a new incarnation; late messages from
before the rebuild are rejected.

Stop the shard's nodes and executors first. Always inspect with `--dry-run`
before writing.

**All-in-one server**. Restore the store, database, session files and original
keys first. With the server stopped and no existing `/data/agentd/node`, use
the store URL from your installation. For a store at `/data/store`, run

```bash
everruns-server agentd restore --single-node-data /data/agentd --store file:///data/store --dry-run
everruns-server agentd restore --single-node-data /data/agentd --store file:///data/store
```

For standalone `agentd serve`, pass its own data directory to
`agentd restore --single-node-data`. If a stopped node survived, move its
directory aside and pass that path with `--survivor` to both commands.
The rebuild saves the local address that startup will reuse.

**One-node shard after disk loss** (into a fresh empty `/data` volume):

```bash
docker compose stop agentd executor
docker compose run --rm --no-deps agentd restore --shard 0 --node 1=/data --dry-run
docker compose run --rm --no-deps agentd restore --shard 0 --node 1=/data
docker compose up -d agentd executor
```

**Three-node shard that lost two nodes:** pass the stopped survivor's data
directory so nothing it received is lost, alongside empty directories for all
three nodes:

```bash
agentd restore --shard 0 --survivor /mnt/survivor-data \
  --node 1=/data/1 --node 2=/data/2 --node 3=/data/3
```

The survivor must still hold the object store's last shipped log entry (or have
purged exactly through it) so restore can verify snapshot continuity. If that
overlap was purged, restore stops rather than loading an unverified snapshot;
use another survivor or restore from the object store alone.

**Point-in-time restore**, for example before a bad release: add `--at` with an
RFC 3339 timestamp. Everything after that moment is discarded from the shard:

```bash
agentd restore --shard 0 --at 2026-11-22T14:00:00Z --node 1=/data --dry-run
```

**One organization only**, on a running data plane, leaving all other
organizations untouched:

```bash
agentd restore-org --org <org-id> --at 2026-11-22T14:00:00Z
```

In the container image the binary is `/app/agentd-testnode`; Compose and Helm
supply `AGENTD_TOPOLOGY` and `AGENTD_STORE`, which restore commands also read.

## Moving from data plane v1

Data plane v1, where the Platform's workers ran every agent, is retired.
Everruns 0.55 moves what v1 still holds onto the data plane on its own, every
two minutes: every organization still on v1, and each of its sessions that is
not archived, with its conversation, values, secrets, workspace files and SQL
databases.

Later versions no longer carry that move. If your install still has
organizations on v1, upgrade to 0.55 first, let it move them (the server logs
`v1 session moved` for each), then upgrade further. Archived sessions stay
readable either way.

## How it is tested

Every promise on this page is covered by automated tests: crash tests of the
write-ahead log, formal models of session moves, spend grants, and epochs,
fault-injection tests that kill shard nodes and executors mid-turn, real
object-store conformance checks (`store-check`), and recurring disaster drills
that destroy a full shard under load and rebuild it from object storage.
