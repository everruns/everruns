---
title: Guarantees & Operations
description: What agentd promises about committed writes and tool side effects, failure costs for 1-node vs 3-node shards, Prometheus metrics, and point-in-time restore.
sidebar:
  label: Guarantees & Operations
---

This page describes what `agentd` guarantees about your sessions and data, what
each failure mode costs, how to monitor it with Prometheus, how to run
point-in-time restores, and (when running inside the Everruns Platform) how to
move organizations from data plane v1.

One image, `ghcr.io/everruns/agentd`, runs every data-plane role:

| Role | Does | Keeps state |
| --- | --- | --- |
| Shard node | Holds sessions: messages, events, workspace files, and SQLite databases. A shard is one node, or three nodes replicating via Raft. | Its data directory (`/data`) and an object store |
| Executor | Runs turns: calls models and tools, writing each step back to the shard. | None; a turn continues on another executor if it stops |
| Gateway / Edge | Serves the HTTP API (standalone `--install`) or routes Platform session calls to each session's shard (`edge`). | None |

For running `agentd` on its own, see [Quickstart](/agentd/quickstart/) and
[Production & HA](/agentd/production/). For running it inside the Platform, see
[Docker Compose](/getting-started/docker-compose/#data-plane),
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

## Move organizations from v1

When running `agentd` as the Everruns Platform's data plane, upgrading from a
pre-v2 install leaves older organizations on the legacy workers (v1); new
organizations start on `agentd`. Move existing organizations with
`dataplane move-orgs` from the admin image against the Platform database and
encryption keys. Each organization switches to `agentd` and its sessions move
one by one with their conversation, values, secrets, and files (active turns
are skipped; re-run to pick them up). Session ids stay unchanged.

```bash
# Docker Compose: on the stack's network, with its .env
docker run --rm --network everruns_default --env-file .env \
  -e DATABASE_URL=postgres://everruns:everruns@postgres:5432/everruns \
  ghcr.io/everruns/everruns-admin:$EVERRUNS_TAG \
  dataplane move-orgs local <org-id> <org-id> ...
```

On Kubernetes, run the same image as a Job with `DATABASE_URL` and the
`everruns` Secret (`SECRETS_ENCRYPTION_KEY`, `EVERRUNS_DP_TOKEN`,
`EVERRUNS_DP_KEY`); the data plane id is `local`. Pass `-` to read org ids from
stdin. Useful companions:

- `dataplane check-orgs <org-id> ...`: dry-check which sessions would be
  refused (for example, an unsupported agent definition) without moving
  anything.
- `dataplane move <org-id>` / `dataplane status <org-id>`: move or check one
  organization.
- `dataplane settle-moved <org-id> ...`: pause legacy worker sandboxes left
  running for sessions moved before automatic pause landed.
- `dataplane to-v1 local [<org-id> ...]`: return organizations that have never
  run a session on `agentd` back to v1 (sessions that already ran on `agentd`
  do not move back).

Installs no longer offer v1 for new organizations; a self-hosted server still
reads `EVERRUNS_DATA_PLANE=v1` until v1 is removed.

## How it is tested

Every promise on this page has an automated test that fails if the promise
breaks: crash tests of the WAL, formal models of session moves, spend grants,
and epochs, fault-injection tests killing nodes and executors mid-turn, real
object-store conformance checks (`store-check`), and a weekly disaster drill
that destroys a whole shard under load and rebuilds it. Full test inventory:
[guarantees](https://github.com/everruns/everruns/blob/main/knowledge/execution/data-plane-v2/guarantees.md)
and [testing](https://github.com/everruns/everruns/blob/main/knowledge/execution/data-plane-v2/testing.md).
