---
title: agentd
description: "A durable runtime for AI agent sessions. Run one process locally, then scale horizontally across independent cells, executors, and S3."
sidebar:
  label: Overview
---

`agentd` stores your AI agents' sessions (conversation history, workspace files,
and SQLite databases) and runs their model and tool turns reliably, even when
machines crash or restart. Think of it as a database and job runner built
specifically for AI agents.

You can use `agentd` in two ways:

- **Standalone**, as the backend behind your own application. Push agent
  definitions and model keys in, create sessions tagged with your own labels,
  send messages, and read back one live event and usage feed (`GET /v1/stream`).
  `agentd` has no users, login, UI, or billing of its own: your app stays in
  charge of who can do what, and `agentd` enforces the concurrency and spend
  limits your app sets.
- **Inside the Everruns Platform**, where the Platform's API server, database,
  and web UI use the same runtime through `agentd-hosted`. This companion adds
  Everruns integrations and product assets; the control plane serves hosted
  capabilities and credentials over signed MCP services. Platform routing runs
  in the separate `everruns-edge` executable.

For standalone deployments, one binary (`agentd`) and one container image
(`ghcr.io/everruns/agentd`) run every role, from a single local process to a
multi-cell cluster. Your application can supply its own MCP services and
capability catalog; the generic runtime contains no Platform catalog or
embedded Platform documentation.

## Where to start

| Goal | Start here |
| --- | --- |
| Start `agentd` locally, push an agent, run a session, and read its events in 2 minutes | [Quickstart](/agentd/quickstart/) |
| Follow complete Python and Rust walkthroughs (controller, private client tools, custom binary) | [Examples](/agentd/examples/) |
| Set up auth, TLS, per-customer limits and spend caps, secret sources, S3, and HA on Kubernetes | [Production & HA](/agentd/production/) |
| Look up every HTTP endpoint, query parameter, and response shape | [HTTP API](/agentd/api/) |
| Read failure guarantees, Prometheus monitoring, cluster inspection, and point-in-time restore | [Guarantees & Operations](/agentd/operations/) |

## How it works and how cells scale

![agentd horizontal scaling architecture: your app calls stateless Gateways over HTTP and reads GET /v1/stream; Gateways route each session to one of many independent Raft Cells (shards); adding Cells scales session capacity while adding stateless Executors scales concurrent turns; Cells ship logs to S3 every 10 seconds and ship-first before non-repeatable tools, while Executors page idle history on demand and call LLM providers, tools, MCP servers, and sandboxes.](./architecture.svg)

Every `agentd` deployment is built from four simple parts:

1. **Stateless Gateways (`:7700`)** are the HTTP front door. Your app sends
   agent definitions, secrets, spend limits, and user messages here. Gateways
   authenticate requests (API keys, JWKS, or mTLS), route each session call to
   the cell that owns that session, and serve **`GET /v1/stream`**: one
   chronological event feed covering every session in your deployment (messages,
   tool calls, turn results, token usage, dollar cost, and agent updates),
   readable with a bookmark cursor or over Server-Sent Events (SSE).
2. **Independent Cells** *(called **shards** in CLI commands and Prometheus
   metrics)* store and own session state. Each cell holds a slice of your
   sessions in memory, writes every committed step to disk via Raft replication
   (1 node in local dev, or 3 nodes across availability zones in high
   availability), and copies immutable history segments and snapshots to object
   storage every 10 seconds. Idle sessions unload their full history to object
   storage and keep only ~20 KB of metadata in RAM until their next message
   arrives.
3. **Stateless Executors** run the actual agent turns: calling LLM providers,
   MCP servers, client-side tools, and sandboxes, and committing each step back
   to the session's cell. Executors keep no durable state: if one crashes
   mid-turn, another executor picks up cleanly from the last committed step.
4. **Object Storage (S3 or a local directory)** holds durable log segments,
   cold session history, the 30-day event stream, and point-in-time restore
   snapshots.

### How scaling works in practice

- **Start in one process, grow into a cluster.** On your laptop, `agentd serve`
  runs a gateway, one single-node cell, and one executor inside a single process
  writing to local disk. In production, you run the exact same binary as
  separate gateways, 3-node replicated cells across zones, stateless executors,
  and S3. Your app keeps calling the same HTTP endpoints without changing a line
  of code.
- **Sessions, not customers, are the unit of placement.** Any cell can hold
  sessions for any customer. New sessions land on the least loaded cell, so a
  single large customer spreads cleanly across many cells instead of hitting one
  database ceiling, while thousands of small customers pack tightly onto shared
  cells.
- **Scale storage and compute independently.** Nothing central sits on the turn
  path:
  - Need room for **more sessions**? Add **cells** (each cell has its own Raft
    group and memory budget).
  - Need **more concurrent turns**? Add **executors** (every executor pulls work
    from all cells based on its free memory).
  - Need **more HTTP or SSE connections**? Add **gateways**.
- **Hot cells rebalance without copying history.** When a cell gets busy or
  needs to drain for maintenance, `agentd` moves individual sessions to another
  cell at a turn boundary. Because history already lives in S3, a move only
  transfers compact session metadata and updates the routing directory. Your app
  never tracks which cell owns a session and never sees a gap in its event
  stream.

## Runnable examples

Three working examples use `agentd` standalone with no control plane (see
[Examples](/agentd/examples/)):

| Example | What it shows |
| --- | --- |
| [Multi-tenant controller](/agentd/examples/controller/) | A backend in stdlib Python: model keys, agents from files, customers as groups with spend caps, session labels, and reading `/v1/stream` for per-customer cost. |
| [Client-side tools](/agentd/examples/client-tools/) | Tools that stay inside your app: the agent pauses on `client_side` tool calls, your app runs them against its own data, and posts results back to resume the turn. |
| [Custom Rust binary](/agentd/examples/custom-binary/) | `agentd` embedded in your own Rust binary via `StandardHost`, with a model provider and native tool compiled directly into your daemon. |

## How agentd fits in Everruns

Everruns offers three runtime shapes over the same agent, session, and event
model:

| | Framework (`everruns` crate) | `agentd` (standalone) | Everruns Platform |
| --- | --- | --- | --- |
| **Runs as** | In-process inside your Rust binary | Standalone server or multi-cell cluster | Control plane (API + PostgreSQL + UI) + `agentd` |
| **Talk to it via** | Rust API | HTTP API, SSE stream, and `agentd` CLI | REST API, SDKs, CLI, MCP, channels, and UI |
| **Owns users & orgs** | Your app | Your app (via session labels & groups) | Built in |
| **Durability** | In-memory or local SQLite | Replicated Raft cells + S3 | Replicated Raft cells + S3 + PostgreSQL |
| **Best when** | You want agents inside a Rust app with zero extra services | You already have your own app, auth, and UI and want a durable agent backend | You want multi-tenant orgs, channels, schedules, and an operator UI out of the box |

Next: [Quickstart](/agentd/quickstart/).
