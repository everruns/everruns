---
title: Architecture
description: How Everruns is structured, a control plane for configuration and an agentd data plane that runs sessions, and the design choices behind the API-first, headless approach.
sidebar:
  order: 3
---

Everruns is **API-first** and **headless**. The web UI is optional, the SDKs are optional, and the entire platform is reachable through a documented REST API. This page explains how it is split and why.

## A control plane and a data plane

A running Everruns deployment has two halves:

- The **control plane** is the API server and PostgreSQL. It owns everything about *what* runs: organizations, people, auth, agents, harnesses, capability settings, secrets, connections, providers and budgets. It serves the management API, the UI and MCP, and pushes each organization's configuration to the data plane whenever it changes.
- The **data plane** is [agentd](/sre/agentd/). It owns the *running*: every session's messages, events, workspace files and SQL databases live in an agentd **shard**, agentd **executors** run the turns (model calls and tools), and the agentd **edge** is the one address the proxy sends session calls to.

![Platform overview: your application calls the API through the proxy; session calls go to the agentd edge, which sends each one to its session's shard; executors run the turns against the model providers; the API server and PostgreSQL hold configuration and push it to the data plane.](../images/architecture/platform-overview.svg)

A turn never touches the API server or PostgreSQL. The executor reads the agent's definition and sealed secrets from what the control plane pushed, checks spend against an allowance the shard holds, writes each step to the shard's replicated log and streams events to the client from the shard. The data plane reports usage, cost and session summaries back to the control plane in batches, which drive budgets, billing and session lists.

Hosted capabilities that need the control plane's data (the person's connections, platform commands, knowledge, memory) reach the executor as MCP servers the control plane serves, so a capability runs the same way whichever executor picked up the turn.

The API server runs as several instances behind a load balancer; NATS carries live updates between them. A **background worker** process runs the control plane's own jobs: agent triggers, scheduled channel posts, cleanup of leased resources. The data plane grows by adding executors for more turns and shards for more sessions. [Physical Architecture](/advanced/physical-architecture/) describes each deployable component, which ones are required, and how they connect.

:::note[Data plane v1 is deprecated]
Earlier releases ran turns on the API server's worker pool, with every session in PostgreSQL ("data plane v1"). New organizations run on agentd. v1 is deprecated and will be removed; move existing organizations with [`dataplane move-orgs`](/sre/agentd/#move-organizations-from-v1).
:::

## Why split the two?

You could run the agentic loop in the API server process and keep sessions in the same database as everything else. Everruns used to, and moved away from it for four reasons:

1. **LLM calls are long.** A single turn easily spends 10 to 60 seconds in network I/O. Tying that to the API process caps API throughput and makes deploys painful.
2. **Nothing central on the turn path.** When every turn reads and writes the central database, that database caps how many agents run at once. A shard holds its sessions in memory, replicated across its nodes, and keeps history in an object store, so capacity grows by adding shards.
3. **Failure isolation.** A misbehaving tool that hangs an executor does not take down the API, and a shard that is down affects only the sessions on it.
4. **Durability.** An executor can stop mid-turn and another continues the turn from the session's log. See [Durable execution](/explanation/durable-execution/).

End users only ever see the REST API: the proxy decides which half answers.

## Why headless

Most agent platforms ship a chat UI and treat the API as a side-channel. Everruns inverts this: the API is the product, and the UI is one client among many (the SDK, the CLI, customer-built apps, and the bundled management UI all consume the same endpoints).

The consequences:

- Every feature has to land in the API before it lands in the UI. There are no "UI-only" features.
- You can ship Everruns as backend infrastructure for a product whose UI looks nothing like ours.
- Multitenancy, auth, and quotas are enforced at the API layer, so you cannot accidentally bypass them by using a different client.

The [management UI](/features/ui/) exists for operators, configuring providers, browsing sessions, debugging events, not as the primary interaction surface. It is not required in production.

## Why REST + SSE, not WebSockets

Sessions need a bidirectional flow: the client posts messages, the server streams events. WebSockets would be a natural fit, but Everruns uses **REST for writes and SSE for reads**.

- REST is cacheable, debuggable with `curl`, and works through ordinary reverse proxies.
- SSE is a one-way streaming protocol that works through HTTP/1.1, HTTP/2, and HTTP/3 with no special infrastructure.
- The events you'd want to push to the server (cancel, new message) are infrequent enough that a `POST` is the right shape.

Combined with `since_id` resumption and 5-minute connection cycling, clients reconnect routinely and resume without missing events.

## Multitenancy and isolation

Everruns is organization-scoped end-to-end:

- All resources (agents, sessions, capabilities, providers) belong to exactly one organization.
- API keys carry an org membership; the API enforces the boundary on every request.
- Sessions are isolated at the database row level, there is no cross-session filesystem or key-value access.
- Secrets are encrypted at rest with envelope encryption: each value gets its own data key, wrapped by a rotatable deployment-wide key.

## Where the boundaries are

Things the control plane owns: auth, organizations, agent definitions and their revisions, secrets and connections, providers, budgets and billing, the background task queue, the capability registry, the MCP catalog, and the summaries it keeps for session lists and search.

Things the data plane owns: sessions and everything inside them (messages, events, workspace files, SQL databases), the turns running on them, and the restore points in the object store. Executors keep no state of their own: they read and write the session through its shard.

Things your application owns: the agent definitions, the prompt design, and the channel-specific glue (Slack apps, webhooks, schedules). The platform is intentionally neutral about *what* you build with it.

The platform is also neutral about the model vendor: agents can use OpenAI, Anthropic, Gemini, and the other [providers](/providers/), and switching one does not change the agent definition.

## Further reading

- [Physical Architecture](/advanced/physical-architecture/): the API server, agentd, PostgreSQL, the object store, NATS and Valkey, and how they connect.
- [Data plane (agentd)](/sre/agentd/): what agentd promises about your sessions and how to run it.
- [Concepts](/getting-started/concepts/): the entities the API exposes.
- [Durable execution](/explanation/durable-execution/): how a turn survives a crashed executor.
- [API Reference](/api/): every endpoint.
