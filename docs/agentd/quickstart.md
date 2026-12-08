---
title: agentd Quickstart
description: "Start a standalone agentd install locally, in Docker, or on Kubernetes, push a model key and agent, run a session, and read the stream."
sidebar:
  label: Quickstart
---

This guide starts a standalone `agentd` install, pushes a model key and an
agent definition, runs a session, and reads the ordered install stream back.

For auth, TLS, groups, spend limits, scoped secrets, S3 storage, and
high-availability clusters, continue to [Production & HA](/agentd/production/).
Every route is documented in the [HTTP API reference](/agentd/api/).

## 1. Start an install

`agentd serve` runs a whole install in one process: a one-node shard that keeps
sessions, an executor that runs turns, and the HTTP API on port 7700.

### Single binary (fastest for local dev)

Each [GitHub release](https://github.com/everruns/everruns/releases) ships the
`agentd` binary for Linux (x86_64 and arm64) and macOS (Apple silicon and
Intel). With `--dev`, `agentd` serves without API keys on localhost only and
automatically pushes provider keys found in your environment (`OPENAI_API_KEY`,
`ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, `MISTRAL_API_KEY`):

```bash
export OPENAI_API_KEY=sk-...
agentd serve --dev --data ./agentd-data
```

Check that it is ready:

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

Callers send the secret as `Authorization: Bearer <secret>`. With `--dev`
above, omit the `Authorization` header.

### Kubernetes

`agentd k8s up` installs the official `agentd` Helm chart (requires `kubectl`
and `helm`). In a terminal it asks which context to use, whether to run one pod
or high availability, S3 details for HA, and whether to copy provider keys from
your shell. `--yes` skips prompts and uses the current context:

```bash
agentd k8s up
agentd k8s port-forward &
export AGENTD_URL=http://127.0.0.1:7700 AGENTD_KEY="$(agentd k8s key)"
```

Re-run `agentd k8s up` to repair the install or update flags (`--store`,
`--group-label`, `--slots`, `--memory-budget-mb`, `--set key=value`); existing
keys never rotate unexpectedly. `agentd k8s status`, `logs`, `uninstall` (keeps
the volume and keys), and `destroy` (deletes everything after confirmation)
cover the rest. With Helm directly:

```bash
kubectl create secret generic agentd-keys --from-file=api-keys=keys/api-keys
helm install agentd oci://ghcr.io/everruns/charts/agentd --set apiKeys.existingSecret=agentd-keys
```

## 2. Push a model key and an agent

A secret holds a value; binding it to a model provider makes it the key that
provider is called with. Here an OpenAI key is bound as the install-wide key
for `openai` (with `serve --dev`, `OPENAI_API_KEY` from your environment is
already pushed automatically):

```bash
curl -fsS -X PUT http://localhost:7700/v1/secrets/openai-key \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d "{\"value\": \"$OPENAI_API_KEY\", \"bind\": {\"model\": \"openai\"}}"
```

Agents use the standard [agent definition](/reference/agent-package/) format,
pushed by id:

```bash
curl -fsS -X PUT http://localhost:7700/v1/agents/helper \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"name": "helper", "instructions": "Answer briefly.", "model": {"provider": "openai", "model": "gpt-6.2-sol"}}'
```

The response includes the agent's `revision`. Pushing the same definition again
is a no-op (`"changed": false`); pushing a change creates the next revision.
A definition `agentd` cannot build is rejected at push (`400`), never at the
first turn.

To keep agents in git, place one `.json` or `.yaml` file per agent in a folder
(the file stem is the agent id) and push the whole folder:

```bash
agentd push ./agents --url http://localhost:7700 --api-key "$AGENTD_KEY"
```

Add `--prune` to delete agents on the install that no longer have a file.
Running sessions keep the revision they started with.

## 3. Run a session

### From the CLI

Use `agentd run` for a single prompt or `agentd chat` for an interactive
session until Ctrl-D. Both accept `--url`, `--api-key` (or `AGENTD_URL`,
`AGENTD_API_KEY`), and repeated `--label name=value` flags:

```bash
agentd run helper "What is agentd?" --label customer=c-42 --api-key "$AGENTD_KEY"
agentd chat helper --label customer=c-42 --api-key "$AGENTD_KEY"
```

Pass `-` as the prompt to `agentd run` to read from standard input. `chat`
prints the new session id on stderr so you can inspect it afterward.

### Over HTTP

Create a session with arbitrary labels your app uses to locate it later:

```bash
SESSION=$(curl -fsS -X POST http://localhost:7700/v1/sessions \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"agent_id": "helper", "labels": {"customer": "c-42", "channel": "web"}}' \
  | jq -r .id)
```

Send a message. `?wait=true` blocks until the turn finishes; without it, the
call returns immediately while the turn runs asynchronously:

```bash
curl -fsS -X POST "http://localhost:7700/v1/sessions/$SESSION/messages?wait=true" \
  -H "Authorization: Bearer $AGENTD_KEY" -H 'content-type: application/json' \
  -d '{"text": "What is agentd?"}'
```

Labels stay immutable for the session's lifetime and ride on every event and
stream record. List sessions by label with
`GET /v1/sessions?label=customer=c-42`. `agentd` automatically attaches
`agentd.agent` (the pushed agent id) and reserves the `agentd.` prefix.

A standalone client can also set, read, and delete string values in the
session's storage at `/v1/sessions/{id}/storage/values/{key}`. Each read
returns only the named value (a missing key returns `404`). Send
`{"value": "..."}` with `PUT`, and use `DELETE` to remove it. Values are
limited to 256 KiB. Session secrets use the separate
`/v1/sessions/{id}/secrets/{name}` route and are never returned as values.

## 4. Read the stream

`GET /v1/stream` is one ordered log of everything that happened in the install:
session events, turn model usage and cost, session summaries, and agent/setting
changes. Every record carries its session's labels:

```bash
curl -fsS "http://localhost:7700/v1/stream?label=customer=c-42&wait=20" \
  -H "Authorization: Bearer $AGENTD_KEY"
```

Each response returns `{"data": [...], "cursor": "..."}`. Pass the cursor back
as `after=` to read the next page with each record delivered once. `wait=`
holds the request open up to 30 seconds until new records arrive. Filter by
repeated `label=name=value` and by `type=` (record kinds like `Usage`,
`Session`, `Event`, or event types like `turn.completed`).

Send `Accept: text/event-stream` to receive the same records as Server-Sent
Events with the cursor as the SSE `id`, so reconnecting with `Last-Event-ID`
picks up cleanly. The stream retains 30 days; an expired cursor returns
`410 Gone`.

## Next steps

- [Production & HA](/agentd/production/): multi-tenant groups and spend limits,
  scoped secrets and external secret resolvers, auth, TLS, S3, and 3-node HA.
- [HTTP API](/agentd/api/): complete endpoint reference.
- [Guarantees & Operations](/agentd/operations/): commit guarantees, failure
  matrix, Prometheus metrics, `agentd inspect`, and point-in-time restore.
- Try the three runnable examples in the repository:
  [agentd-standalone](https://github.com/everruns/everruns/tree/main/examples/agentd-standalone),
  [agentd-client-tools](https://github.com/everruns/everruns/tree/main/examples/agentd-client-tools),
  and [agentd-assistant](https://github.com/everruns/everruns/tree/main/examples/agentd-assistant).
