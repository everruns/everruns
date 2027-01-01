---
title: Architecture
description: How the Everruns Platform is structured into a control plane for configuration and an agentd data plane that runs sessions, and why it is API-first and headless.
sidebar:
  order: 3
---

The Everruns Platform is **API-first** and **headless**. The web UI is
optional, the SDKs are optional, and every capability is reachable through a
documented HTTP API.

This page explains how the Platform is split into a control plane and an
`agentd` data plane, and why. If you want `agentd` on its own without the
control plane, see [agentd](/agentd/); if you want agents inside your own Rust
process, see the [Framework](/framework/).

## A control plane and a data plane

A running Everruns Platform deployment has two halves behind one reverse proxy:

- The **control plane** is the API server and PostgreSQL. It owns everything
  about *what* runs: organizations, users, auth, agents, harnesses, capability
  settings, secrets, connections, providers, channels, and budgets. It serves
  the management API, the web UI, and MCP, and pushes each organization's
  resolved configuration to the data plane whenever it changes.
- The **data plane** is [agentd](/agentd/). It owns the *running*: each
  session's messages, events, workspace files, and SQLite databases live in an
  `agentd` **shard** backed by an object store (S3 or a local directory),
  stateless `agentd` **executors** run turns (model calls and tools), and the
  platform-owned **edge** (the `edge` role, its own small `everruns-edge` binary) routes session requests
  to the shard that holds each session. Credential exchange and Platform API
  routing belong to that edge, outside generic agentd. The **file service**
  (`fsd`) lets sandboxes mount a session's files (see
  [Session files in sandboxes](#session-files-in-sandboxes)).

![Platform overview: your application calls one reverse proxy; management calls go to the API server and PostgreSQL (control plane), while session and SSE calls go to the agentd data plane (edge, shards with object store, the file service that sandboxes mount session files from, and stateless executors calling LLM providers). Control plane pushes configuration and receives batched usage and summaries from shards.](../images/architecture/platform-overview.svg)

Callers talk to one URL; the reverse proxy sends management calls to the API
server and session calls to the platform edge.

A running turn never touches the API server or PostgreSQL. The executor reads
the agent definition and sealed secrets from what the control plane pushed,
checks spend against an allowance the shard holds, commits each step to the
shard's Raft log, and streams events directly from the shard. In the
background, `agentd` ships log segments to the object store every 10 seconds
and reports batched usage, cost, and session summaries back to the control
plane for budgets, billing, and session lists.

Hosted capabilities that need control-plane data (user connections, platform
commands, knowledge, memory) reach the executor as MCP servers served by the
control plane, so they behave identically on every executor.

The API server scales horizontally behind the proxy, with NATS carrying live
updates between instances and a **background worker** running control-plane
jobs (agent triggers, scheduled channel posts, leased-resource cleanup). The
data plane scales independently: add shards for more sessions and executors for
more concurrent turns. See [Physical Architecture](/advanced/physical-architecture/)
for every deployable component and port.

## Session files in sandboxes

A session's workspace files live in its shard, but a sandbox runs at its
provider (Daytona, for example), outside the deployment. On a Daytona sandbox,
the files appear at `/workspace` through a FUSE mount instead of being copied in:

- The sandbox runs `fsdmount`, a small client that it downloads from `fsd`
  when the mount is set up.
- `fsdmount` reads and writes the session's files through `fsd`, on the
  deployment's public address under `/v1/fsd/`. File contents go from `fsd`
  to the object store, and the shard records each change, so a file the agent
  writes in the sandbox is a session file as soon as it is saved. The console
  and the API see it at once.
- Each mount uses a short-lived token for one session and one sandbox. A
  replaced or deleted sandbox loses access.
- `fsd` keeps no state and runs as its own service, so a burst of file traffic
  cannot take session routing down with it.

Only a new sandbox mounts, because a mount hides whatever the folder already
held. A sandbox created before mounting was enabled, or one whose first mount
failed, keeps getting the session's files copied in before each command for
its whole life. With a mount, repository checkouts stay on the sandbox's own
disk under `/repos`. See [File service (fsd)](/agentd/fsd/) for how it works
and [Sandbox Templates](/features/sandbox-templates/) for what agents see.

The deployment needs a public address that the sandbox provider can reach (the
Helm chart's `publicUrl`, or `PUBLIC_APP_URL` in Docker Compose). Without one,
sandboxes get one-way copies as before.

## Why split the two?

You could run the agentic loop in the API server process and store every
session in PostgreSQL. Earlier versions of Everruns did, and moved away from it
for four reasons:

1. **LLM calls are long.** A single turn regularly spends 10 to 60 seconds in
   network I/O. Running turns inside API request handlers caps API throughput
   and makes deploys disruptive.
2. **Nothing central on the turn path.** When every turn reads and writes one
   central database, that database caps how many agents can run in parallel.
   `agentd` shards keep active sessions in Raft-replicated memory with history
   in S3, so capacity grows horizontally by adding shards.
3. **Failure isolation.** A slow or misbehaving tool on an executor cannot take
   down the API server, and a degraded shard affects only the sessions placed
   on it.
4. **Durability.** If an executor crashes mid-turn, another executor takes over
   under a higher epoch and resumes from the session's committed log. See
   [Durable execution](/explanation/durable-execution/).

## Why headless

Most agent platforms ship a chat UI and treat the API as a side-channel.
Everruns inverts this: the API is the primary interface, and the UI is one
client among many (the SDKs, CLI, your own applications, and the bundled
management UI all call the same endpoints).

The consequences:

- Every feature lands in the API before it lands in the UI. There are no
  UI-only features.
- You can run Everruns as backend infrastructure behind an application whose UI
  looks nothing like ours.
- Multitenancy, auth, and quotas are enforced at the API boundary, so no client
  can bypass them.

The [management UI](/features/ui/) exists for operators (configuring providers,
inspecting sessions, debugging events) and is optional in production.

## Why REST + SSE, not WebSockets

Sessions need a bidirectional flow: clients post messages and servers stream
events. Everruns uses **REST for writes and Server-Sent Events (SSE) for
reads**:

- REST writes are straightforward to debug with `curl`, retry with idempotency
  keys, and route through standard HTTP proxies.
- SSE streams work over HTTP/1.1, HTTP/2, and HTTP/3 without special upgrade
  infrastructure.
- Client-to-server actions (send a message, cancel a turn, approve a tool call)
  are discrete requests where `POST` is the right shape.

Combined with `since_id` cursor resumption against the session's committed
event log, clients reconnect routinely across restarts or shard moves without
gaps or duplicates.

## Multitenancy and isolation

Everruns enforces organization boundaries across both planes:

- **Control plane:** organizations, agents, harnesses, capabilities, providers,
  and session summaries are scoped to one organization in PostgreSQL. API keys
  and session tokens carry an organization claim checked on every request.
- **Data plane (`agentd`):** each session owns an isolated event log, virtual
  filesystem, and SQLite database inside its shard. There is no cross-session
  filesystem or key-value access. The edge verifies short-lived signed org
  tokens using the control plane's JWKS.
- **Secrets at rest:** control-plane secrets use envelope encryption; when
  pushed to `agentd`, each organization's secrets are sealed with that
  organization's data key (wrapped by `EVERRUNS_DP_KEY`) and opened only by
  executors running a turn.

## Where the boundaries are

- **Control plane owns:** auth, organizations, agent definitions and revisions,
  secrets and connections, providers, channels, budgets and billing, the
  background task queue, the capability registry, the MCP catalog, and session
  summaries for lists and search.
- **Data plane (`agentd`) owns:** sessions and everything inside them
  (messages, events, workspace files, SQLite databases), turn execution,
  replicated Raft logs, and object-store restore points. Executors hold no
  durable state.
- **Your application owns:** agent definitions, prompts, custom tools, and any
  product UI or channel glue. Everruns is neutral about both what you build and
  which model vendor you use ([providers](/providers/)).

If you already have your own auth, tenant model, and UI, you can skip the
control plane and run [`agentd` standalone](/agentd/).

## Further reading

- [Physical Architecture](/advanced/physical-architecture/): every process,
  port, PostgreSQL, NATS, Valkey, and reverse-proxy route.
- [agentd](/agentd/): run `agentd` standalone or read its
  [guarantees, metrics, and restore procedures](/agentd/operations/).
- [Durable execution](/explanation/durable-execution/): how turns recover from
  crashed executors and shard failovers.
- [Concepts](/getting-started/concepts/): the entities the API exposes.
- [API Reference](/api/): every Platform REST endpoint.
