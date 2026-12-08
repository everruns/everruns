---
title: agentd HTTP API
description: Every HTTP route served by a standalone agentd install, with request shapes, query parameters, and responses.
sidebar:
  label: HTTP API
---

The API served by `agentd serve` (or `agentd gateway --install`). See the
[Quickstart](/agentd/quickstart/) for a walkthrough and
[Production & HA](/agentd/production/) for auth, TLS, and groups.

Every route except `/health` requires a credential: an API key or JWKS bearer
token in `Authorization: Bearer <...>`, or an mTLS client certificate. Errors
return an HTTP status code with a plain-text reason.

Names (agent ids, secret names, group values, label names) allow letters,
digits, `-`, `_`, and `.`, up to 128 characters.

## Agents

| Route | Behavior |
| --- | --- |
| `PUT /v1/agents/{agent}` | Push an [agent definition](/reference/agent-package/). Returns `{"id", "revision", "changed"}`: pushing the same definition keeps its revision (`changed: false`). Returns `400` if `agentd` cannot build it. |
| `GET /v1/agents` | Returns `{"data": [{"id", "revision", ...}]}`. |
| `GET /v1/agents/{agent}` | Returns the agent at its current revision with its definition. |
| `DELETE /v1/agents/{agent}` | Deletes the agent. Running sessions keep the revision they started with. |

## Secrets

A secret body specifies one source and, for a model key, a provider binding:

```json
{
  "value": "sk-...",
  "bind": {
    "model": "openai",
    "provider_type": "openai",
    "base_url": "https://...",
    "api": "chat_completions"
  }
}
```

- **Source**: `value` (stored, sealed with the group's data key), `env` (an
  environment variable read on the executor; requires `--env-secrets`), or
  `resolve: {"ref": "..."}` (resolved via the operator's `AGENTD_RESOLVER_URL`;
  requires `--allow-secret-resolver`). The sealed record authenticates the
  source type; records pushed with the legacy in-band marker must be pushed
  again.
- **`bind.model`**: provider name agents reference in `model.provider`.
- **`provider_type`**: driver name when `bind.model` is not a built-in driver
  (`openai`, `anthropic`, `openrouter`, `gemini`, `mistral`, ...); `base_url`
  and `api` configure OpenAI-compatible endpoints.

| Route | Scope |
| --- | --- |
| `PUT`, `DELETE /v1/secrets/{name}` | Install-wide |
| `PUT`, `DELETE /v1/groups/{group}/secrets/{name}` | One group |
| `PUT`, `DELETE /v1/agents/{agent}/secrets/{name}` | One agent's sessions |
| `PUT`, `DELETE /v1/sessions/{session}/secrets/{name}` | One session |
| `GET /v1/secrets` | Names and revisions of the install's secrets; values never leave. |

`PUT` returns `{"name", "scope", "revision"}`. A turn uses the narrowest key
bound to its provider: session, then agent, then group, then install.

## Groups

When `--group-label` is set, that label's value identifies each session's
group.

| Route | Behavior |
| --- | --- |
| `PUT /v1/groups/{group}` | Set `{"limit": <concurrent turns>, "suspended": <bool>, "spend_usd": <dollars>}`. Omit a field to clear it. |
| `GET /v1/groups/{group}` | Returns `{"group", "limit", "suspended", "spend_usd", "spent_usd", "reserved_usd"}`. |

## Sessions

| Route | Behavior |
| --- | --- |
| `POST /v1/sessions` | Create a session: `{"agent_id": "...", "labels": {...}}`, or `{"agent": <definition>, "labels": {...}}` for a one-off agent. The group label is required when `--group-label` is set. Returns the session with its `id`. |
| `GET /v1/sessions?label=k=v&limit=n` | List sessions matching every `label`, newest first (`limit` up to 1000, default 100). |
| `GET /v1/sessions/{session}` | Get session details. |
| `POST /v1/sessions/{session}/messages` | Send `{"text": "..."}`. `?wait=true` waits until the turn ends and returns its status and output. A sealed turn returns `status: "failed"` with its reason. |
| `GET /v1/sessions/{session}/messages` | List messages in the session. |
| `GET /v1/sessions/{session}/events` | List session events (`?since_id=` to resume). |
| `GET /v1/sessions/{session}/sse` | Stream session events as Server-Sent Events. |
| `POST /v1/sessions/{session}/cancel` | Cancel the running turn. |
| `POST /v1/sessions/{session}/tool-approvals` | Answer tool calls waiting for approval. |
| `POST /v1/sessions/{session}/tool-results` | Return results for `client_side` tool calls. |
| `GET`, `PUT`, `DELETE /v1/sessions/{session}/storage/values/{key}` | Read, set (`{"value": "..."}`, up to 256 KiB), or delete one string value in the session's storage. Missing keys return `404`. Session secrets stay on `/secrets/{name}` and are never returned here. |

Labels are fixed at creation. `agentd` sets `agentd.agent` (the pushed agent
id) automatically and refuses any other `agentd.` label name.

Session detail (`GET /v1/sessions/{session}`) and `?wait=true` responses include
`"api_version": "v1"`. Existing session diagnostics keep their field names. The
public response is defined separately from shard storage types, so internal
state changes do not silently add response fields.

## Stream

`GET /v1/stream` returns `{"data": [records], "cursor": "..."}`.

| Parameter | Meaning |
| --- | --- |
| `after` | Cursor from an earlier page: returns records after it, each once. Without it, reads from the oldest retained record. |
| `wait` | Seconds to hold the request open when nothing is new (up to 30). |
| `label` | `name=value`; repeat to require multiple labels. |
| `type` | Record kind (`Usage`, `Session`, `Event`, ...) or session event type (`turn.completed`); repeat for multiple filters. |
| `limit` | Records per page (default 500, max 5000). |

With `Accept: text/event-stream`, records stream as Server-Sent Events with each
record's cursor as `id`; reconnecting with `Last-Event-ID` resumes cleanly.

Each record carries `type`, `shard`, `incarnation`, `index`, and `ordinal` (its
position), `group`, `at_unix_ms`, the session's `labels`, and kind-specific
fields. Cursors older than the 30-day retention window return `410 Gone`.

## Health

`GET /health` returns `ok` without credentials.

## Inspection

Read-only fleet inspection routes run the shard inspector from the gateway
using the normal install credential (keeping the internal fleet token on the
server). Add `?json=true` for JSON instead of formatted text:

- `GET /v1/inspect/shards`
- `GET /v1/inspect/session/{id}`
- `GET /v1/inspect/moves`

```bash
agentd inspect --url https://agentd.example.com --api-key "$AGENTD_API_KEY" shards
```
