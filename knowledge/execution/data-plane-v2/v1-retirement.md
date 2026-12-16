---
type: Decision
title: Retiring data plane v1
description: "How the worker data plane (v1) is removed: what was true first, the order, how installs still on v1 move, and what stays."
tags:
  - execution
  - data-plane-v2
  - operations
---

# Retiring data plane v1

Part of [design.md](design.md). Data plane v2 (agentd) runs every organization. v1, where the
Platform's own workers ran each session's turns, is retired: the owner decided on 2026-12-04 to
retire it after a week of green nightlies, moved every hosted organization on 2026-12-09/10, and
asked for the removal on 2026-12-10.

## What held first

- **Scale.** The 75 000-agent run passed the load gate on the live fleet (SaaS repository,
  `knowledge/operations/load-testing.md`).
- **Parity.** Capabilities run natively or through an [injected server](platform-on-engine.md).
  Check [nightly workflows](e2e-workflows.md) and the parity verifier separately. Placement
  alone does not establish that every workflow passes.
- **Every hosted organization moved.** `everruns-server dataplane move-orgs <plane> all-v1` left no
  organization without a placement row. That count does not check remaining sessions or returned
  placements. The hosted service's schedules run from v2 (one schedule store per
  session, on its shard).
- **Background jobs left the workers.** Agent triggers, scheduled channel runs and the
  leased-resource sweep run on the server's cluster job pool (`background/worker_jobs.rs`).

## Installs still on v1 move on their own

Decision (owner, 2026-12-10): a self-hosted install that upgrades is moved automatically, not
refused at start. The move is the one proven on every hosted organization, keeps each session's
id, record and history, and is resumable, so an upgrade needs no operator step.

- The v1 retirement job (`domains/data_plane/retire_v1.rs`) is a cluster job every two minutes on
  any server with a default data plane. It puts each organization still on v1 on that plane and
  moves each session that is not archived, the same move as `move-orgs`
  (`domains/data_plane/moves.rs`).
- A return to the same plane reuses the key its shard retained. The job rotates through
  organizations and resumes interrupted session scans. These cursors are per replica and
  may be lost on restart. Durable placement and move state determine which work remains.
- A turn a worker still holds is waited for. A turn nothing will finish (no live lease, untouched
  for two minutes) is ended first with the same events a person's cancel records, then the session
  moves. A turn waiting on tool results is left to the tool result timeout.
- Archived sessions stay where they are and stay readable from the control plane's database (no
  migration, nothing purged). One unarchived later moves on the next run.
- What the data plane refuses stays on v1 untouched and is logged once per reason per replica.
- Without a default data plane, the server logs an error at start: nothing moves v1's
  organizations.

## What goes

1. **Nothing is put on v1 any more** (first removal PR). `EVERRUNS_DATA_PLANE=v1`,
   `EVERRUNS_DEFAULT_DATA_PLANE_SINCE`, local `DATA_PLANE=v1` and `everruns-server dataplane to-v1` are
   gone; the retirement job moves what is left.
2. **The worker turn loop goes** (second removal PR): the task worker, its session actor runtime,
   the engine host and the trusted worker gRPC link (port 9001, `WORKER_GRPC_AUTH_TOKEN`, the
   signed internal blob paths), with the worker binary and image and its Deployment in Helm,
   Compose, local dev and CI. `DEV_MODE` no longer runs a worker in-process: a single-process
   install is `everruns-server all-in-one`, which carries its own one-node data plane. The chaos
   and stress harnesses, the turn-latency benches and the local v1 capacity lab went with it, since
   each drove v1 workers. The hosted service drops its worker on adoption.
3. **The worker crate folds into the server** (third removal PR): what is left (the control plane
   activity bodies the cluster job pool runs, the session-path adapters custom workers use) moves
   into the server, with the `WorkerService` protocol and the worker ingress floor.

The first two ship in one release, after the release that moved background jobs off the workers.

## What stays

- **Session records in Postgres.** Moved and archived sessions keep their v1 rows and events (soft
  state, never purged), so history, cost and audit reads keep working.
- **Customer-hosted workers.** Pull and HTTPS custom workers have their own listener, and their
  sessions run on the control plane by design ([custom workers](../../operations/custom-workers.md)).
  The control plane's session paths for sessions not on a data plane stay for them.
- **The move tooling.** `move`, `move-orgs`, `check-orgs` and `settle-moved` stay for operators who
  want to watch a move or use another data plane.
- **The control plane's commands behind injected servers.** Platform commands, credentials and the
  person's MCP servers answer shard tool calls through `domains/data_plane/calls.rs`.
- **The `/dp/v1` contract**, which is the control plane and data plane protocol's version, not
  data plane v1.
- **The database custody guard** that refuses an older CLI's return-to-v1 write while feed custody
  is pending.
