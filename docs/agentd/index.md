---
title: agentd
description: "The durable runtime that holds agents' sessions and runs turns: start in one process, scale to Raft shards and S3, standalone or as the Platform's data plane."
sidebar:
  label: Overview
---

`agentd` is the durable execution runtime for Everruns agents. It holds each
session's conversation log, workspace files, and SQLite databases, and runs
model and tool turns with crash recovery.

You can run `agentd` in two ways:

- **On its own**, as the backend for your own application, the way you run a
  database: push agent definitions and model keys in, create labeled sessions,
  send messages, and read one ordered stream of events, usage, and cost out.
  It has no users, organizations, UI, or billing of its own: your application
  decides who may do what, and `agentd` enforces the limits your application
  sets.
- **As the Everruns Platform's data plane**, where the control plane (API
  server and PostgreSQL) manages organizations, auth, channels, and the web UI
  and pushes resolved agent configuration into `agentd`.

One binary (`agentd`) and one container image (`ghcr.io/everruns/agentd`) run
every role: single-process `serve`, Raft shard `node`, stateless `executor`,
stateless `gateway` / `edge`, `push`, `run`, `chat`, `inspect`, `restore`, and
`k8s`.

## Where to start

| Goal | Start here |
| --- | --- |
| Start a local install, push an agent, run a turn, and read the stream in 2 minutes | [Quickstart](/agentd/quickstart/) |
| Configure auth, TLS, groups, spend limits, scoped secrets, S3, and 3-node HA on Kubernetes | [Production & HA](/agentd/production/) |
| Look up every standalone HTTP endpoint, query parameter, and response shape | [HTTP API](/agentd/api/) |
| Understand durability guarantees, failure costs, Prometheus alerts, and point-in-time restore | [Guarantees & Operations](/agentd/operations/) |

## How agentd fits in Everruns

Everruns gives you three runtime shapes over the same agent, session, and event
model:

| | Framework (`everruns` crate) | `agentd` (standalone) | Everruns Platform |
| --- | --- | --- | --- |
| **Runs as** | In-process inside your Rust binary | Standalone daemon or Raft cluster | Control plane (API + PostgreSQL + UI) + `agentd` |
| **Talk to it via** | Rust API | HTTP API, SSE stream, and `agentd` CLI | REST API, SDKs, CLI, MCP, channels, and UI |
| **Owns users & orgs** | Your app | Your app (mapped via session labels & groups) | Built in |
| **Durability** | In-memory or local SQLite hosting | Replicated Raft WAL + object store (S3) | Replicated Raft WAL + object store (S3) + PostgreSQL |
| **Best when** | You want agents inside a Rust app with zero services | You have your own app/auth/UI and want a durable agent backend | You want multi-tenant orgs, channels, schedules, and an operator UI |

## How it works

![agentd architecture: your application pushes agents, keys, groups, and messages to the Gateway (:7700) and reads one ordered SSE stream from /v1/stream; a Raft Shard replicates session logs, workspace files, SQLite DBs, spend caps, and sealed keys with quorum fsync and ships segments to S3 every 10 seconds plus ship-first writes; Stateless Executors claim turns under monotonic epochs and call LLM providers, MCP servers, sandboxes, and optional secret resolvers.](./architecture.svg)

A standalone `agentd` install has three moving parts (collapsed into one
process by `agentd serve`, or deployed separately for high availability):

1. **Shard nodes** hold sessions in memory backed by a fsynced Raft write-ahead
   log (1 node, or 3 nodes across zones) and copy log segments and restore
   points to an object store (S3 or local directory) every 10 seconds.
2. **Executors** pull owed turns from shards, call LLM providers and tools
   (including MCP servers, sandboxes, and client-side tools), and commit each
   step back to the session's shard under a monotonic epoch. Executors hold no
   durable state: if one stops mid-turn, another continues from the session log.
3. **Gateways** serve the push API (`/v1/agents`, `/v1/secrets`, `/v1/groups`,
   `/v1/sessions`) and the ordered install stream (`/v1/stream`).

Nothing central sits on the turn path. Add shards for more sessions, and add
executors for more concurrent turns.

## Runnable examples

Three working examples in the repository use `agentd` directly with no control
plane. Each runs nightly against a real model
([check script](https://github.com/everruns/everruns/blob/main/scripts/check-agentd-examples.sh)):

| Example | What it shows |
| --- | --- |
| [agentd-standalone](https://github.com/everruns/everruns/tree/main/examples/agentd-standalone) | A controller app in stdlib Python: model keys, agents from files, customers as groups with spend limits, labels, and the stream for each customer's cost. |
| [agentd-client-tools](https://github.com/everruns/everruns/tree/main/examples/agentd-client-tools) | Tools your app runs: the agent calls `client_side` tools, the turn waits, and the app answers through `POST /v1/sessions/{session}/tool-results`. |
| [agentd-assistant](https://github.com/everruns/everruns/tree/main/examples/agentd-assistant) | `agentd` embedded in your own Rust binary via `StandardHost`, with a model provider and a tool that live inside your binary. |

Next: [Quickstart](/agentd/quickstart/).
