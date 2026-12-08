---
title: Production & High Availability
description: "Configure agentd for production: per-tenant groups and spend caps, scoped secrets, named MCP services, auth, TLS, S3 storage, and 3-node Raft HA."
sidebar:
  label: Production & HA
---

This page covers running `agentd` in production: isolating tenants with groups,
scoping model keys and external secret resolvers, securing the API, backing
state with S3, and running a high-availability cluster.

For durability promises, Prometheus alerts, and disaster recovery, see
[Guarantees & Operations](/agentd/operations/).

## Group sessions for limits, spend, and keys

Start an install with a group label (`--group-label org` or
`AGENTD_GROUP_LABEL=org`) and every session must supply that label. Its value
names the session's group (for example, your customer or tenant id). Each group
gets:

- **Its own limits**, configured with `PUT /v1/groups/{group}`:
  - `limit`: maximum concurrent turns.
  - `suspended`: stop starting new turns immediately.
  - `spend_usd`: hard lifetime model-spend ceiling in USD. A turn that would
    exceed it stops before calling the model.
- **Its own data encryption key**, used to seal its secrets.
- **Its own secrets** (`PUT /v1/groups/{group}/secrets/{name}`), which its
  sessions resolve before install-wide secrets.

Without `--group-label`, every session shares one group (the install).

## Model keys and secret sources

A turn calls its LLM provider with the narrowest secret bound to that provider:

| Precedence | Scope | Route |
| --- | --- | --- |
| 1 (narrowest) | Session | `PUT /v1/sessions/{session}/secrets/{name}` |
| 2 | Agent | `PUT /v1/agents/{agent}/secrets/{name}` |
| 3 | Group | `PUT /v1/groups/{group}/secrets/{name}` |
| 4 (fallback) | Install | `PUT /v1/secrets/{name}` |

A new or updated secret applies to turns within 30 seconds. Secret values never
leave `agentd`: `GET /v1/secrets` returns names and revisions only.

A secret's value can come from three sources:

- **`value`**: stored and sealed with the group's data key; only executors open
  it.
- **`env`**: the name of an environment variable read on the executor. Disabled
  by default outside `--dev`; enable with `--env-secrets`
  (`AGENTD_ENV_SECRETS=true`). When enabled, `agentd` also pushes provider keys
  present in its environment (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`,
  `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, `MISTRAL_API_KEY`) as install-wide
  keys.
- **`resolve`**: `{"ref": "..."}`, resolved dynamically by your own service so
  keys never rest in `agentd`. The executor calls `POST <resolver>/resolve`
  with `{"name", "ref", "group"}` and caches the returned `value` for
  `expires_in` seconds. Configure `AGENTD_RESOLVER_URL` (and optional
  `AGENTD_RESOLVER_TOKEN` bearer token) and enable with
  `--allow-secret-resolver` on `serve` (or `AGENTD_ALLOW_SECRET_RESOLVER=true`
  on separate executors). Secrets cannot override the operator's resolver URL.

## Named MCP service roots

When an MCP capability points to a server whose address differs across
environments, name a service root on each process that runs turns (`serve`,
`node`, or `executor`):

```bash
agentd serve --data ./agentd-data --api-keys-file ./keys/api-keys \
  --service catalog=https://catalog.example/api
```

Agent capability `url` fields can then reference `${services.catalog}/mcp`.
Names resolve when the agent is built; an unknown name is refused. Standard MCP
network egress policy still applies to the resolved URL.

## Authentication and TLS

Without `--dev`, `agentd` refuses to start unless at least one authentication
mechanism is configured:

- **API keys**: `--api-keys-file` (one `id:secret` per line, secret at least 24
  characters) or `AGENTD_API_KEYS` (comma-separated).
- **JWKS tokens**: `AGENTD_JWKS_URL` for bearer tokens signed by your identity
  provider.
- **mTLS client certificates**: enable TLS with `--tls-cert` and `--tls-key`
  (PEM), and add `--client-ca` to require client certificates signed by that
  CA.

`/health` answers without credentials. The first authenticated caller that
pushes becomes the install's controller; pushes from another caller are refused
so two apps cannot overwrite each other's agents.

Both `agentd serve` and `agentd gateway --install` accept `--tls-cert`,
`--tls-key`, and `--client-ca`. `serve` opens its public listener only after
its local shard is ready, and on `SIGTERM` or `SIGINT` drains active turns for
up to 30 seconds before stopping.

## Storage and encryption key

`--data` holds the shard's Raft log and local snapshots and, by default, a
local directory object store (`<data>/store`) for history, restore points, and
the stream. On a single disk, losing the disk loses everything.

For durable production storage:

1. Point `AGENTD_STORE` at an object store off the shard's machine, such as
   `s3://my-bucket/agentd`. Verify the bucket before relying on it with
   `agentd store-check`.
2. Provide `AGENTD_DP_KEY` (32 random bytes, base64: `openssl rand -base64 32`)
   from your secret manager instead of relying on `<data>/dp.key`. It wraps
   every group's data key; losing it makes sealed secrets unrecoverable.

## Capacity sizing

- `--slots` (`AGENTD_SLOTS`, default `64`): concurrent turns per executor.
- `--memory-budget-mb` (`AGENTD_MEMORY_BUDGET_MB`, default `1024`): memory
  sessions may hold in the shard before idle ones unload. Set the container's
  memory limit to roughly **1.5×** this budget so snapshots have headroom.

## High-availability cluster

`agentd serve` runs one node. To survive a lost machine or availability zone
with zero data loss and zero downtime, run the roles apart over one shared
object store:

- A **3-node Raft shard** (`agentd node`) across zones to replicate session
  state.
- Stateless **executors** (`agentd executor`) to run turns; scale horizontally
  for turn concurrency.
- Stateless **gateways** (`agentd gateway --install`) to serve the same HTTP
  API and stream.

On Kubernetes, `agentd k8s up --ha` deploys this topology with the official
Helm chart:

```bash
kubectl create namespace agentd
kubectl -n agentd create secret generic s3 \
  --from-literal=AWS_ACCESS_KEY_ID=... \
  --from-literal=AWS_SECRET_ACCESS_KEY=... \
  --from-literal=AWS_REGION=us-east-1
agentd k8s up --ha \
  --store s3://my-bucket/agentd \
  --store-secret s3 \
  --executors 2 \
  --gateways 2
```

`--store-secret` mounts its keys into the pods' environment (add `AWS_ENDPOINT`
and `AWS_ALLOW_HTTP=true` for S3-compatible stores such as SeaweedFS or MinIO).
In HA mode, `--slots` applies per executor and `--memory-budget-mb` per shard
node. The API, keys, and CLI commands stay identical to a single-pod install.

An install keeps its shape (one-pod vs `--ha`) from its first `up`: to move
from one pod to HA, install the HA cluster under a new `--name`.
