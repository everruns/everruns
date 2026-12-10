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
- **Parity.** Every capability in the capability matrix runs on a shard, natively or through an
  injected server ([native vs injected](platform-on-engine.md)), and the nightly v2 check passes.
- **Every hosted organization moved.** `everruns-dataplane move-orgs <plane> all-v1` left no
  organization on v1, and the hosted service's schedules run from v2 (one schedule store per
  session, on its shard).
- **Background jobs left the workers.** Agent triggers, scheduled channel runs and the
  leased-resource sweep run on the server's cluster job pool (`background/worker_jobs.rs`).

## Installs still on v1 move on their own

Decision (2026-12-10, the recommended option, taken under the owner's standing rule to go with
the recommendation; the owner may still choose refusing to start instead): a self-hosted install
that upgrades is moved automatically, not refused at start. The move is the one proven on every hosted organization, keeps each session's
id, record and history, and is resumable, so an upgrade needs no operator step.

- The v1 retirement job (`domains/data_plane/retire_v1.rs`) is a cluster job every two minutes on
  any server with a default data plane. It puts each organization still on v1 on that plane and
  moves each session that is not archived, the same move as `move-orgs`
  (`domains/data_plane/moves.rs`).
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
   `EVERRUNS_DEFAULT_DATA_PLANE_SINCE`, local `DATA_PLANE=v1` and `everruns-dataplane to-v1` are
   gone; the retirement job moves what is left.
2. **The worker turn loop goes** (second removal PR): the task worker, its session actor runtime,
   the engine host and the trusted worker gRPC link, with the worker binary and image and its
   Deployment in Helm, Compose, local dev and the hosted service. What is left of the worker crate
   folds into the server.

Both ship in one release, after the release that moved background jobs off the workers.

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
