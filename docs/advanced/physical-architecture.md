---
title: Physical Architecture
description: The physical components that make up an Everruns deployment, the API server, agentd, PostgreSQL, the object store, NATS, Valkey and the reverse proxy, and how they fit together.
sidebar:
  order: 25
---

The [architecture](/explanation/architecture/) page describes the *logical* shape of Everruns: a control plane that holds configuration and a data plane, agentd, that holds and runs sessions. This page goes one level deeper and describes the *physical* components an operator actually deploys, what each one is for, when it is optional, and how data flows between them.

![Physical Architecture](./physical-architecture.svg)

## Components at a glance

| Component | Role | Required | Default port |
|-----------|------|----------|--------------|
| Reverse proxy | TLS termination; sends session calls to the agentd edge and everything else (`/api`, `/mcp`, `/.well-known/*`) to the API server, the rest to the UI | Yes (or equivalent ingress) | 443 |
| API server | REST API, MCP, auth, configuration; pushes each organization's configuration to agentd and takes its usage feed | Yes | 9000 (HTTP), 9001 (gRPC) |
| agentd shard nodes | Hold sessions: messages, events, workspace files, SQL databases. A shard is one node, or three that keep copies of each other | Yes | 7000 |
| agentd executors | Run turns: model calls and tools, each step written back to the session's shard | Yes | 7001 |
| agentd edge | The address the proxy sends session calls to; finds each session's shard | Yes | 7100 |
| Object store | S3 (or a compatible store, or a directory): the shards' log copies and restore points | Yes | – |
| Worker | The control plane's background jobs: agent triggers, scheduled channels, leased-resource cleanup | Yes | – (outbound only) |
| PostgreSQL 17 | Organizations, agents, secrets, connections, budgets, the background task queue, session summaries | Yes | 5432 |
| NATS | Live updates across API server instances, task notifications | Optional for one API server instance, required for more | 4222 |
| Valkey | Distributed sliding-window rate limiting across API server instances | Optional | 6379 |
| Management UI | Operator interface for agent and provider configuration | Optional | – (served by proxy) |
| Tenant egress proxy | Gives tenant outbound traffic its own address, per-org limits and usage counts | Optional | 4750 (proxy), 4751 (health) |

agentd never talks to PostgreSQL, NATS or Valkey. It gets each organization's agents, sealed secrets, connections and limits from the API server's pushes, and reports usage, cost and session summaries back in batches. A turn reads and writes only its session's shard, so the API server and PostgreSQL are off the turn path.

:::note[Data plane v1 is deprecated]
Earlier releases ran turns on a pool of workers that leased sessions from the API server, with every session in PostgreSQL ("data plane v1"). New organizations run on agentd. v1 is deprecated and will be removed; move existing organizations with [`dataplane move-orgs`](/sre/agentd/#move-organizations-from-v1).
:::

## PostgreSQL, the only required stateful component

PostgreSQL holds the control plane's authoritative state: everything about *what* runs. Session history lives in agentd and its object store, not here; PostgreSQL keeps a summary of each session for lists, search and billing. With the default `STORAGE_BLOB_BACKEND=db`, file and image bytes also live there. With `STORAGE_BLOB_BACKEND=s3`, bytes live in the configured object store, so recovery needs both the database and that store. Preserve the deployment's encryption keys separately; a database backup alone cannot recover encrypted secrets. See [Object storage](/sre/environment-variables/#object-storage-s3-compatible-blob-backend).

What lives in PostgreSQL:

- Organizations, people, agents and their revisions, harnesses, capability config
- Encrypted LLM provider credentials, connections, MCP server registrations
- The durable task queue for background work (claimed via `SKIP LOCKED`) and its schedules
- Session summaries the data plane reports, budgets and usage roll-ups
- The history of sessions that ran on data plane v1, kept after they move

Operational requirements:

- **PostgreSQL 17.** UUIDv7 is implemented via a custom SQL function; PG 18's native `uuidv7()` will be adopted once it is widely available on managed services.
- **Direct connection for `LISTEN/NOTIFY`.** Pooled or proxied endpoints (PgBouncer, Neon `-pooler`, RDS Proxy) interleave notification frames with query traffic. Set `DATABASE_URL` to the pooled endpoint for normal queries and `DATABASE_UNPOOLED_URL` to a direct session-scoped endpoint for listeners. Startup fails fast if the configured listener URL looks pooled.
- **Pool sizing.** Each instance reads the database's `max_connections` at startup and, with `EXPECTED_INSTANCES=N` set, takes its share of it, so resizing PostgreSQL resizes the pools ([pool sizing](/sre/environment-variables/#database-pool-sizing)).
- **Migrations.** Auto-applied on server startup via embedded sqlx migrations, protected by a PostgreSQL advisory lock so multiple control-plane instances can boot together without racing.

See [`docs/sre/environment-variables.md`](/sre/environment-variables/) for the full list of database-related variables.

## NATS, required for more than one control-plane instance

Live session events (what a chat streams over SSE) are pushed from the instance that published them to the instances serving the clients. NATS carries that push between instances. How a control-plane instance delivers them depends on its setup, and `/health` reports the choice as `event_delivery`:

| Setup | `event_delivery` | Behavior |
|-------|------------------|----------|
| `NATS_URL` set and reachable | `nats` | Events reach every instance. Delta events (`output.message.delta`, `reason.thinking.delta`, `tool.output.delta`, and voice transcript deltas) skip PostgreSQL and use Core NATS pub/sub without retained replay. Durable events still persist to PG, so SSE reconnection via `since_id` keeps working. |
| One instance, no `NATS_URL` | `in_memory` | Events are pushed inside the one process. Every event, deltas included, is also written to PG. Correct for a single control-plane instance only. |
| `NATS_URL` awaiting startup recovery, or `EXPECTED_INSTANCES` above 1 with no `NATS_URL` | `polling` | Each open stream polls PostgreSQL for new events (100 ms while busy, backing off to 1 s while quiet). Every event is written to PG. Streams stay correct across instances, at the cost of extra queries and latency. `/health` reports `status: degraded`, and the system doctor shows a warning. |

Run more than one control-plane instance only with NATS, and set `EXPECTED_INSTANCES` so an instance started without NATS falls back to polling instead of in-memory delivery. The system doctor flags a problem when several instances run and any of them uses in-memory delivery, because clients on one instance would miss events published through another.

If `NATS_URL` is configured but startup connection attempts fail, the server retries
in the background every 30 seconds (each attempt is bounded to 20 seconds), while
continuing to serve through PostgreSQL polling. Once connected, it cycles existing
polling SSE streams with a `disconnecting` notice. Clients reconnect with their
last durable cursor, subscribe before replay, and deduplicate overlapping durable
events. `/health` and the system doctor then report `nats` instead of `polling`.
Deployments without `NATS_URL` remain on their selected fallback.

Live session delivery uses Core NATS pub/sub, not a retained JetStream event stream.
Durable events are replayed from PostgreSQL and carry a persisted sequence/cursor. Events delivered ephemerally through NATS do not carry a durable sequence and must not advance the reconnect cursor. Token deltas remain best-effort,
including during reconnects; completed messages remain in durable session history.

NATS also carries task notifications: `task.available.{activity_type}` subjects replace PG `NOTIFY` for waking the background worker, dropping notification latency from about 30 ms to about 1 ms. Only the API server connects to NATS; the worker talks to the server over gRPC, and agentd streams session events from its own shards.

## Valkey, optional distributed rate limiting

Valkey is a Redis-compatible key-value store (a Linux Foundation fork of Redis). Everruns uses it for exactly one thing: sliding-window rate limiting that is coordinated across control-plane instances.

When `VALKEY_URL` is not set, rate limiting falls back to an in-memory governor, accurate per-instance, but with N instances behind a load balancer a single IP can consume up to N× the intended budget. Set `VALKEY_URL` when you run more than one control-plane instance and need a shared budget.

Connection details:

- Accepts `redis://`, `rediss://` (TLS), `valkey://`, `valkeys://` (TLS) schemes
- Uses atomic Lua scripts for sliding-window counters
- **Fail-open:** if Valkey is unreachable, the rate limiter allows the request rather than rejecting traffic on a side-channel outage
- Only the API server connects to Valkey; the worker and agentd do not need access

## agentd, the data plane

One image, `ghcr.io/everruns/agentd`, runs the three data plane roles:

- **Shard nodes** hold sessions in memory and in a replicated log on their data directory. A write is committed on one node, or on two of a shard's three, before agentd answers it. Every 10 seconds the shard copies its log to the object store, which is what a shard is rebuilt from and what point-in-time restores read.
- **Executors** run turns. They keep no state: an executor writes each step to the session's shard under an epoch, and if it stops, another executor continues the turn from the session's log. Add executors for more concurrent turns.
- **The edge** is the one address the proxy sends session calls to. It finds the shard that holds each session and forwards the call; calls it does not own go to the API server.

Add shards for more sessions; nothing on a turn's path crosses shards. What agentd promises about committed writes, how much a failure can cost with one or three nodes per shard, and how to watch, check and restore it are on [Data plane (agentd)](/sre/agentd/).

The API server and agentd share two values, `EVERRUNS_DP_TOKEN` and `EVERRUNS_DP_KEY`: the token authenticates the link (`/dp/v1`) and the key wraps the secrets the API server pushes. Without the token the API server refuses every data plane call. See [Environment Variables](/sre/environment-variables/#data-plane-v2).

## Worker, the control plane's background jobs

The worker runs the control plane's own durable tasks: agent triggers, scheduled channel posts, leased-resource cleanup and the stale-task reaper. It has no database connection, no encryption key and no durable local state; it claims tasks from the API server over gRPC. See [Worker authentication](/sre/runbooks/durable-mode-setup/) for the `WORKER_GRPC_AUTH_TOKEN` and optional mTLS setup that secures this internal channel.

## Reverse proxy contract

A reverse proxy (or platform ingress that enforces the same routes) is mandatory in production:

| Route | Destination | Notes |
|-------|-------------|-------|
| `/api/v1/platform/sessions*`, `/api/v1/platform/commands*`, `/api/v1/platform/workspaces/{id}/fs*` (and the same paths without `platform/`) | agentd edge, then the API server | Disable proxy buffering for SSE. The edge forwards calls it does not own to the API server |
| `/api/*` | API server | |
| `/mcp` | API server | Do **not** rewrite under `/api` |
| `/.well-known/*` | API server | OAuth discovery; do **not** rewrite |
| `/health` | API server | Health check target |
| Everything else | UI | If UI is deployed; otherwise 404 |

TLS terminates at the proxy. The worker's gRPC port, the shard and executor ports and the `/dp/v1` link stay on the private network: never expose them publicly. See [`local/Caddyfile`](https://github.com/everruns/everruns/blob/main/local/Caddyfile) and [`infra/docker-compose/docker-compose.yaml`](https://github.com/everruns/everruns/blob/main/infra/docker-compose/docker-compose.yaml) for working configurations.

## Outbound traffic

The API server, the worker and agentd's executors all make outbound calls, and Everruns splits them in two:

- **Platform traffic** is what the deployment itself owns: LLM providers, the utility model, system email, sandbox provider APIs. It always leaves directly, from the deployment's own address.
- **Tenant traffic** is what an agent, a capability, an MCP server or an integration chooses: web fetches, tool calls to third-party APIs, remote MCP servers. Every such request goes through one boundary, the egress service, which applies the policy below and writes an audit line with its org, session and decision (`everruns::egress::audit` log target).

### Egress policy

`EVERRUNS_EGRESS_POLICY` decides which public hosts tenant traffic may reach:

| Mode | Behavior |
|------|----------|
| `open` (default) | Any public host. |
| `curated-writes` | GET and HEAD reach any public host; writes, MCP and integration traffic need the built-in allowlist. |
| `curated-all` | Every request needs the allowlist. |

In both curated modes a built-in deny list is checked first, URLs are capped at 2048 characters and IP-literal hosts are refused. An organization can be granted extra hosts or open egress for its own traffic; see [Network Access Control](/advanced/network-access/). Private, loopback and cloud metadata addresses are refused in every mode, with DNS pinned so a lookup cannot be swapped between the check and the connection.

### Tenant egress proxy

Set `EVERRUNS_EGRESS_PROXY_URL` and `EVERRUNS_EGRESS_PROXY_SECRET` on the API server, the worker and the executors, and tenant traffic leaves through `everruns-egress-proxy` instead of directly. Platform traffic never uses it. You get two things:

- **Its own outbound address.** Give the proxy host a separate public IP. If a tenant's traffic gets that address blocked somewhere, model calls, email and billing keep working, and the address can be replaced without touching the rest of the deployment.
- **Per-org limits and usage.** Each request carries a five-minute token, signed with the shared secret, that names its org and session. The proxy verifies the token, resolves the destination again and refuses non-public addresses and SMTP ports, applies per-org caps, and counts bytes and requests per org and session each minute.

The binary ships in the server image. Limits are off unless you set them, and usage goes to the log (`everruns::egress::usage` target). A control endpoint (`EGRESS_PROXY_CONTROL_URL`) can supply limits per org and receive usage instead. A proxy URL with a missing or short secret fails closed: tenant requests error rather than leave directly. Variables: [Tenant egress proxy](/sre/environment-variables/#tenant-egress-proxy).

```bash
# Proxy host
EVERRUNS_EGRESS_PROXY_SECRET=<32+ random bytes>
EGRESS_PROXY_ORG_RPM=600              # optional caps
EGRESS_PROXY_ORG_BYTES_PER_DAY=5000000000
everruns-egress-proxy

# API server, worker and executors
EVERRUNS_EGRESS_PROXY_URL=http://egress-proxy:4750
EVERRUNS_EGRESS_PROXY_SECRET=<same value>
```

## Development modes

The same binaries collapse into smaller deployments for local work:

- **`DEV_MODE=true` (single process).** Nothing to install or run beside the binary: the server starts a temporary PostgreSQL of its own and deletes it on exit. Data is lost on restart. Useful for UI iteration and API development.
- **`just start-all` (full local).** Brings up PostgreSQL, Valkey and NATS as local processes (no Docker required) and starts the API server, the worker, a three-node agentd shard, an executor and the edge against them. Mirrors production wiring on a single machine.
- **Docker Compose.** The production-shaped topology in one machine; see [Docker Compose](/getting-started/docker-compose/).
- **agentd alone.** `agentd serve --dev` runs a shard, an executor and the edge in one process with no API server or database, as the backend for your own app's agents; see [Run agents with agentd](/getting-started/agentd/).

## Multi-instance deployment

Multiple API server instances can run behind a load balancer with no session affinity:

| Concern | How it stays correct |
|---------|---------------------|
| Database connections | Pools derived from `max_connections`; `EXPECTED_INSTANCES=N` splits it across instances |
| Live updates | NATS subjects fan out to every instance (required for more than one instance; without it, instances poll PostgreSQL and report `degraded`); reconnects are idempotent |
| Background tasks | `SKIP LOCKED` on the durable task queue partitions work across workers |
| Migrations | PostgreSQL advisory lock prevents concurrent runs |
| Rate limits | Valkey-backed sliding-window counters are shared; in-memory falls back to per-instance |
| Session traffic | Goes to agentd, which scales on its own: executors for turns, shards for sessions |

## Further reading

- [Architecture](/explanation/architecture/), the logical model
- [Data plane (agentd)](/sre/agentd/), what agentd promises and how to run it
- [Environment Variables](/sre/environment-variables/), every knob and its default
- [Network Access Control](/advanced/network-access/), per-agent and per-org outbound rules
- [Docker Compose](/getting-started/docker-compose/), a production-shaped local setup
- [Custom backends](/framework/custom-backends/), low-level execution-host composition
