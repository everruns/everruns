---
title: agentd Quickstart
description: "Start agentd locally, in Docker, or on Kubernetes, push a model key and agent, run a session, and read the event stream."
sidebar:
  label: Quickstart
---

This guide starts a standalone `agentd` server, pushes a model key and an agent
definition, runs a session, and reads back the event and usage stream.

For auth, TLS, per-customer namespaces, secret sources, S3 storage, and
high-availability clusters, continue to [Production & HA](/agentd/production/).
Every endpoint is listed in the [HTTP API reference](/agentd/api/).

## 1. Start agentd

`agentd serve` runs everything in one process: a gateway on port 7700, one
single-node cell to store sessions, and an executor to run turns.

### Single binary (fastest for local dev)

Each [GitHub release](https://github.com/everruns/everruns/releases) ships the
`agentd` binary for Linux (x86_64 and arm64) and macOS (Apple silicon and
Intel). With `--dev`, `agentd` listens on localhost without API keys and
automatically imports provider keys from your shell (`OPENAI_API_KEY`,
`ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, `MISTRAL_API_KEY`):

```bash
export OPENAI_API_KEY=sk-...
agentd serve --dev --data ./agentd-data
```

Verify it is ready:

```bash
curl -fsS http://127.0.0.1:7700/health
```

### Docker Compose

Create an API key (`id:secret`, secret at least 24 characters) and start the
official Compose file:

```bash
mkdir -p keys && printf 'app:%s\n' "$(openssl rand -hex 24)" > keys/api-keys
curl -fsSLO https://raw.githubusercontent.com/everruns/everruns/main/infra/agentd/compose.yaml
docker compose up -d
export AGENTD_KEY="$(cut -d: -f2 keys/api-keys)"
curl -fsS http://localhost:7700/health
```

Send the secret in `Authorization: Bearer <secret>` on each call. If you used
`serve --dev` above, omit the `Authorization` header.

### Kubernetes

`agentd k8s up` deploys the official `agentd` Helm chart (requires `kubectl`
and `helm`). In a terminal it asks which context to use, whether to run one pod
or a high-availability cluster, S3 details for HA, and whether to copy provider
keys from your shell. Pass `--yes` to skip prompts and use the current context:

```bash
agentd k8s up
agentd k8s port-forward &
export AGENTD_URL=http://127.0.0.1:7700 AGENTD_KEY="$(agentd k8s key)"
```

Re-run `agentd k8s up` anytime to update flags (`--store`,
`--slots`, `--memory-budget-mb`, `--set key=value`); existing keys never rotate
unexpectedly. `agentd k8s status`, `logs`, `uninstall` (keeps the volume and
keys), and `destroy` (deletes everything after confirmation) handle day-to-day
lifecycle. Or install with Helm directly:

```bash
kubectl create secret generic agentd-keys --from-file=api-keys=keys/api-keys
helm install agentd oci://ghcr.io/everruns/charts/agentd --set apiKeys.existingSecret=agentd-keys
```

## 2. Push a model key and an agent

A secret holds the key. A provider says which driver talks to the vendor and
which secret it uses, and agents refer to the provider by name. With
`serve --dev`, `OPENAI_API_KEY` from your shell is already set up as the
provider `openai`, so you can skip this step:

```bash
curl -fsS -X PUT http://localhost:7700/v1/secrets/openai-key \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d "{\"value\": \"$OPENAI_API_KEY\"}"
curl -fsS -X PUT http://localhost:7700/v1/providers/openai \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"driver": "openai", "secret": "openai-key"}'
```

The command line does the same, and `providers models` lists the models the key
can use, which also checks it:

```bash
export AGENTD_API_KEY="$AGENTD_KEY"
agentd secrets set openai-key --from-env OPENAI_API_KEY
agentd providers set openai --secret openai-key
agentd providers models openai
```

`secrets set` reads the value from a named variable or standard input, never
from an argument. To give one agent its own key, use `agentd providers set-key`.
See [Providers](/agentd/api/#providers) for other vendors and endpoints.

Next, push an [agent definition](/reference/agent-package/) under an id:

```bash
curl -fsS -X PUT http://localhost:7700/v1/agents/helper \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"name": "helper", "instructions": "Answer briefly.", "model": {"provider": "openai", "model": "gpt-6.2-sol"}}'
```

The response includes the agent's `revision`. Pushing the exact same definition
again is a no-op (`"changed": false`); pushing an edit creates the next
revision. Invalid definitions are rejected immediately (`400`) instead of
failing on the first turn.

If you keep agents in git, put one `.json` or `.yaml` file per agent in a folder
(the filename becomes the agent id) and sync the whole folder:

```bash
agentd push ./agents --url http://localhost:7700 --api-key "$AGENTD_KEY"
```

A subfolder with an `agent.toml` (or `agent.md`, `agent.yaml`, `agent.json`)
is an [agent package](/reference/agent-package/): its folder name is the agent
id, and its `instructions_file`, `files/` and skills are sent with it. Each
bundled agent in its `team/` folder is pushed as an agent of its own, under
its manifest `name`. Schedule triggers in a definition run on `agentd` itself
(see [schedule triggers](/agentd/api/#schedule-triggers)).

Add `--prune` to remove agents that no longer have a file. Sessions already in
progress keep the revision they started with.

## 3. Run a session

### From the CLI

Use `agentd run` for a single prompt or `agentd chat` for an interactive chat
until Ctrl-D. Both accept `--url`, `--api-key` (or `AGENTD_URL` and
`AGENTD_API_KEY`), and repeated `--label name=value` flags:

```bash
agentd run helper "What is agentd?" --label customer=c-42 --api-key "$AGENTD_KEY"
agentd chat helper --label customer=c-42 --api-key "$AGENTD_KEY"
```

Pass `-` as the prompt to `agentd run` to read from stdin. `chat` prints the new
session id on stderr so you can inspect it afterward.

### Over HTTP

Create a session with whatever labels your app uses to organize sessions (for
example, customer id or channel):

```bash
SESSION=$(curl -fsS -X POST http://localhost:7700/v1/sessions \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"agent_id": "helper", "labels": {"customer": "c-42", "channel": "web"}}' \
  | jq -r .id)
```

Send a message. `?wait=true` blocks until the turn finishes; omit it to return
immediately while the turn runs in the background:

```bash
curl -fsS -X POST "http://localhost:7700/v1/sessions/$SESSION/messages?wait=true" \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"text": "What is agentd?"}'
```

Labels never change once a session is created, and they appear on every event
and usage record for that session. Filter sessions by label with
`GET /v1/sessions?label=customer=c-42`. `agentd` automatically adds
`agentd.agent` (the agent id) and reserves the `agentd.` prefix.

Your app can also store small string key-value pairs on a session at
`/v1/sessions/{id}/storage/values/{key}` (`PUT` with `{"value": "..."}`, `GET`
for a single key, `DELETE` to remove it; missing keys return `404`, values are
capped at 256 KiB). Session secrets stay on `/v1/sessions/{id}/secrets/{name}`
and are never returned through storage reads.

## 4. Read the event stream

Instead of polling every session one by one, your app can read `GET /v1/stream`:
a single chronological feed of everything happening across `agentd` (session
events, token usage and dollar cost per turn, session summaries, and agent
changes). Every record includes its session's labels so you can filter by
customer, channel, or event type:

```bash
curl -fsS "http://localhost:7700/v1/stream?label=customer=c-42&wait=20" \
  -H "Authorization: Bearer $AGENTD_KEY"
```

Each response returns `{"data": [...], "cursor": "..."}`. Pass the cursor back
as `after=` on the next request to resume without missing or duplicating
records. `wait=` long-polls for up to 30 seconds until new records arrive.
Filter with repeated `label=name=value` and `type=` parameters (record kinds
such as `Usage`, `Session`, `Event`, or specific event types such as
`turn.completed`).

Send `Accept: text/event-stream` to receive the same feed as Server-Sent Events
with each record's cursor as the SSE `id`, so reconnecting with `Last-Event-ID`
picks up right where you left off. Records are retained for 30 days; an expired
cursor returns `410 Gone`.

## Next steps

- [Examples](/agentd/examples/): complete walkthroughs for
  [Multi-tenant controller](/agentd/examples/controller/),
  [Client-side tools](/agentd/examples/client-tools/),
  and [Custom Rust binary](/agentd/examples/custom-binary/).
- [Production & HA](/agentd/production/): per-customer namespaces, scoped
  secrets and external secret resolvers, auth, TLS, S3, and 3-node HA cells.
- [HTTP API](/agentd/api/): complete endpoint reference.
- [Guarantees & Operations](/agentd/operations/): failure guarantees, Prometheus
  metrics, `agentd inspect`, and point-in-time restore.
