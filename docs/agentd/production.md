---
title: Production & High Availability
description: "Configure agentd for production: per-customer namespaces, scoped secrets, named MCP services, auth, TLS, S3 storage, and multi-cell HA."
sidebar:
  label: Production & HA
---

This page covers running `agentd` in production: isolating customers with
namespaces, scoping model keys and external secret resolvers, securing the HTTP API,
storing durable history in S3, and running a high-availability cluster.

For failure guarantees, Prometheus alerts, and disaster recovery, see
[Guarantees & Operations](/agentd/operations/).

## One namespace per customer

Make a namespace per customer (or tenant, app, environment) with
`PUT /v1/namespaces/{ns}`, push its agents and secrets there, and create its
sessions with `POST /v1/namespaces/{ns}/sessions`. Each namespace gets:

- **Its own agents, secrets and settings**: names are unique inside it, and a
  session uses and calls only its own namespace's.
- **Its own data encryption key**, used to seal that namespace's secrets.
- **Its own controls**: `open` (closed, no new turn starts; running turns
  finish) and `max_running_turns` (turns it runs at once, per shard).

`agentd` meters what every turn costs and reports it on the stream (`Usage`
records, with the namespace and the session's labels), but keeps no balances:
spend limits are your controller's. When a customer should stop spending, close
its namespace (`PUT /v1/namespaces/{ns}` with `{"open": false}`); per-session
caps (cost per session and per turn) stay on each session.

## Model keys and secret sources

An agent names a [provider](/agentd/api/#providers), and the provider names the
secret that holds its key. When a turn calls it, `agentd` picks the narrowest
key:

| Precedence | Scope | Route |
| --- | --- | --- |
| 1 (narrowest) | Session | `PUT /v1/sessions/{session}/providers/{provider}` |
| 2 | Agent | `PUT /v1/namespaces/{ns}/agents/{agent}/providers/{provider}` |
| 3 (fallback) | Namespace | `PUT /v1/namespaces/{ns}/providers/{provider}` |

The first two change the key only. A new or updated secret or provider takes
effect on turns within 30 seconds. Upgrade every executor before you set a key
for an agent or session: an older executor uses the namespace's key instead.
Secret values never leave `agentd`: `GET /v1/namespaces/{ns}/secrets` returns
names and revisions only.

Secrets support three sources:

- **`value`**: stored encrypted under the namespace's data key; only executors open
  it, to run a turn or list a provider's models.
- **`env`**: the name of an environment variable read on the executor. Disabled
  by default outside `--dev`; enable with `--env-secrets`
  (`AGENTD_ENV_SECRETS=true`). When enabled, `agentd` also registers provider
  keys found in its environment (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`,
  `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, `MISTRAL_API_KEY`) as the default
  namespace's providers.
- **`resolve`**: `{"ref": "..."}`, fetched dynamically from your own secret
  service so raw keys never rest in `agentd`. The executor calls
  `POST <resolver>/resolve` with `{"name", "ref", "group"}` (`group` is the
  namespace) and caches the
  returned `value` for `expires_in` seconds. Configure `AGENTD_RESOLVER_URL`
  (and optional `AGENTD_RESOLVER_TOKEN` bearer token) and enable with
  `--allow-secret-resolver` on `serve` (or `AGENTD_ALLOW_SECRET_RESOLVER=true`
  on standalone executors). Individual secrets cannot override the operator's
  resolver URL.

## Named MCP service roots

When an MCP capability points to a server whose URL differs between staging and
production, bind a named service root on every process that runs turns (`serve`,
`node`, or `executor`):

```bash
agentd serve --data ./agentd-data --api-keys-file ./keys/api-keys \
  --service catalog=https://catalog.example/api
```

Agent capability `url` fields can then reference `${services.catalog}/mcp`.
Names resolve when the agent is built; an unknown name is rejected. Standard
MCP egress rules still apply to the resolved URL.

A service root supplies an address, not credentials or permission to bypass
egress checks. Operators can also supply capability composition with the global
`--capability-catalog` flag (`AGENTD_CAPABILITY_CATALOG`). On `serve` and
`executor`, `--turn-mcp NAME=URL` and `--credential-mcp NAME=URL` select your
own discovery and typed credential services. Agent definitions cannot choose
those authorities.

Everruns Platform deployments run the same `agentd` binary for every data
plane role. Only the edge, which routes Platform API calls, is a separate small
binary in the same image (`everruns-edge`; `agentd edge` hands over to it). They keep product policy and
provider credentials in the control plane; standalone installations keep their
own composition.

## Sandbox file mounts

Sandboxes run at their provider, outside your install. On providers checked to
support it (Daytona today), a new sandbox mounts the session's files at
`/workspace` with FUSE, instead of getting a copy before each command. Files the
agent writes there are session files as soon as they are saved.

The sandbox downloads the `fsdmount` client from the file service and reaches it
at `/v1/fsd/` on your install's public address. Tell the executors that address:

- `AGENTD_FSD_SANDBOX_URL` on every process that runs turns, such as
  `https://agentd.example.com`.
- Helm chart: `publicUrl`; `agentd k8s up --public-url`.
- Docker Compose: `PUBLIC_APP_URL`.

The address must be reachable from the provider. The file service and executors
need the same nonempty fleet link token to sign mount tokens (`AGENTD_DP_TOKEN`
in split deployments; standalone and all-in-one generate it). Without these
settings, new sandboxes get one-way copies of the session's files; an existing
mount refuses access until its configuration is restored. `agentd serve` and
install gateways serve `/v1/fsd/` themselves; a larger install can run it apart with
`agentd fsd --listen 0.0.0.0:7200`, so heavy file traffic cannot take session
routing down with it. Each mount uses a token scoped to one session and one
sandbox, renewed in place before it expires.

A sandbox chooses once, when it is created: one that started with copies (or
whose first mount failed) keeps copies for its life. See
[File service (fsd)](/agentd/fsd/) for how the mount and the `fsdmount` client
work.

## Authentication and TLS

Outside `--dev`, `agentd` refuses to start unless at least one authentication
method is configured:

- **API keys**: `--api-keys-file` (one `id:secret` per line, secret at least 24
  characters) or `AGENTD_API_KEYS` (comma-separated).
- **JWKS tokens**: `AGENTD_JWKS_URL` for bearer tokens signed by your identity
  provider.
- **mTLS client certificates**: enable TLS with `--tls-cert` and `--tls-key`
  (PEM), and add `--client-ca` to require client certificates signed by that
  CA.

`/health` answers without credentials. The first authenticated caller that
pushes becomes the deployment's controller; pushes from a different caller are
refused so two apps cannot accidentally overwrite each other's agents.

Both `agentd serve` and `agentd gateway --install` accept `--tls-cert`,
`--tls-key`, and `--client-ca`. `serve` opens its public port only after its
local cell is ready, and on `SIGTERM` or `SIGINT` drains active turns for up to
30 seconds before exiting.

## Storage and master encryption key

`--data` holds the cell's Raft write-ahead log and local snapshots, and by
default a local directory object store (`<data>/store`) for history, restore
points, and the event stream. On a single disk, losing that disk loses
everything.

For durable production storage:

1. Point `AGENTD_STORE` at an object store off the machine, such as
   `s3://my-bucket/agentd`. Verify the bucket before relying on it with
   `agentd store-check`.
2. Supply `AGENTD_DP_KEY` (32 random bytes, base64: `openssl rand -base64 32`)
   from your secret manager instead of relying on `<data>/dp.key`. It wraps
   every namespace's data key; losing it makes sealed secrets unrecoverable.

## Capacity sizing

- `--slots` (`AGENTD_SLOTS`, default `64`): concurrent turns per executor.
- `--memory-budget-mb` (`AGENTD_MEMORY_BUDGET_MB`, default `1024`): memory
  sessions may occupy in a cell node before idle sessions unload their history
  to S3. Set the container's memory limit to roughly **1.5×** this budget so
  snapshots have working headroom.

## High availability and scaling cells

`agentd serve` runs one gateway, one single-node cell, and one executor in a
single process. To survive a lost machine or availability zone with zero data
loss and zero downtime, run the three roles separately over one shared S3
bucket:

- **Replicated cells** (`agentd node`): 3 nodes per cell spread across
  availability zones, replicating session state via Raft. *(Cells are called
  `shards` in CLI commands and metrics.)* Add more cells when you need more
  total session capacity; new sessions land on the least loaded cell and hot
  cells rebalance by moving session metadata only.
- **Stateless executors** (`agentd executor`): pull turns from all cells based
  on free memory. Add executors when you need more concurrent turns.
- **Stateless gateways** (`agentd gateway --install`): serve the HTTP API and
  `/v1/stream`. Add gateways for HTTP and SSE connection scale.

A small deployment can skip the gateways: `agentd node --install` (or
`AGENTD_INSTALL=true`) makes each node serve the install's HTTP API and
`/v1/stream` on its own listener, behind the fleet link token. Put a Service
over the nodes and point your controller at it.

On Kubernetes, `agentd k8s up --ha` deploys a 3-node HA cell with separate
executors and gateways using the official Helm chart:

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
In HA mode, `--slots` applies per executor and `--memory-budget-mb` per cell
node. Every HTTP route, API key, and CLI command stays identical to a single-pod
setup.

A Kubernetes deployment keeps its initial shape (one-pod vs `--ha`) from its
first `up`: to switch from one pod to HA, deploy the HA cluster under a new
`--name`.
