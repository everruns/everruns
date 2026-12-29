---
title: agentd HTTP API
description: Every HTTP endpoint served by standalone agentd, with request shapes, query parameters, and responses.
sidebar:
  label: HTTP API
---

The HTTP API served by `agentd serve` (or `agentd gateway --install`). See the
[Quickstart](/agentd/quickstart/) for a walkthrough and
[Production & HA](/agentd/production/) for auth, TLS, and namespaces.

Every route except `/health` requires credentials: an API key or JWKS bearer
token in `Authorization: Bearer <...>`, or an mTLS client certificate. Errors
return an HTTP status code with a plain-text reason.

A JWKS token with the `admin` scope is a controller and may call everything. A
token without it is a **namespace token**: its `org` claim names one namespace
and its `sessions:write` scope lets it create and drive that namespace's sessions
only. Hand one to a browser or an edge server so session traffic reaches `agentd`
without your controller in the path. A fleet's nodes take a namespace token on
session routes (`/v1/sessions/{id}/...`) too, when they have `AGENTD_JWKS_URL`;
every other node route needs the fleet token.

Names (namespaces, agent ids, label names) allow letters, digits, `-`, `_`,
and `.`, up to 128 characters. Secret and setting names can be a
controller's own ids: any text up to 200 bytes without control characters,
`/`, `\`, `@`, or leading or trailing spaces; percent-encode them in the path.

## Namespaces

A namespace is a boundary inside one `agentd`, like a database inside one
PostgreSQL server. It owns its agents, secrets, settings and sessions; names are
unique inside it, and a session uses and calls only its own namespace's agents
and secrets. Give each of your customers (or apps, or environments) one.
`agentd` keeps no money, plans or users: your controller decides what a
namespace may do and closes it when it should stop.

The `default` namespace always exists. The short paths (`/v1/agents`,
`/v1/secrets`, `POST /v1/sessions`) are the default namespace's.

| Route | Behavior |
| --- | --- |
| `PUT /v1/namespaces/{ns}` | Create the namespace, or change the properties the body names; a property left out keeps its value. `open` (default `true`): a closed namespace starts no new turn, schedule or task (within a couple of seconds); running turns finish. `max_running_turns`: turns at once, per shard. `key`: the namespace's data key (32 bytes, base64url), only when creating it, for a controller that wants to open what `agentd` seals for it (a refreshed token on the stream); a different key for an existing namespace returns `409`. `stream_events`: the session event types the stream carries inline for this namespace. Returns `{"namespace", "open", "max_running_turns"}`. |
| `GET /v1/namespaces/{ns}` | Returns the namespace's properties. `404` if it does not exist. |
| `GET /v1/namespaces` | Returns `{"data": [...]}`, every namespace. |
| `DELETE /v1/namespaces/{ns}` | Drop it: its agents, secrets and key go at once, and new sessions are refused. The name is not reused. The default namespace cannot be dropped. Returns `202`. |

Each namespace has its own data key: its secrets are sealed with it, so one
namespace's sessions can never open another's.

## Agents

| Route | Behavior |
| --- | --- |
| `PUT /v1/namespaces/{ns}/agents/{agent}` | Push an [agent definition](/reference/agent-package/). Returns `{"id", "revision", "changed"}`: pushing the same definition keeps its revision (`changed: false`). Returns `400` if `agentd` cannot build it. |
| `GET /v1/namespaces/{ns}/agents` | Returns `{"data": [{"id", "revision", ...}]}`. |
| `GET /v1/namespaces/{ns}/agents/{agent}` | Returns the agent at its current revision with its definition. |
| `DELETE /v1/namespaces/{ns}/agents/{agent}` | Deletes the agent. Running sessions keep the revision they started with. |

`/v1/agents/...` is the same for the default namespace.

### Schedule triggers

An agent definition can carry schedule triggers, and `agentd` runs them on its
own, with no controller:

```json
{
  "name": "housekeeping",
  "instructions": "Keep main green.",
  "model": { "provider": "openai", "model": "gpt-6.2-sol" },
  "triggers": {
    "daily-run": {
      "type": "schedule",
      "config": {
        "cron_expression": "0 8 * * *",
        "timezone": "America/Chicago",
        "session_mode": "session_per_invocation",
        "message": "Run the daily goals."
      }
    }
  }
}
```

- **`cron_expression`**: 5 fields (minute hour day month weekday), or 6 or 7
  with seconds. **`timezone`** is an IANA name, `UTC` by default.
- **`session_mode`**: `session_per_invocation` (the default) creates a new
  session for each run; `shared_session` sends each run's message to one
  session that the trigger keeps. Sessions are labelled
  `agentd.agent=<agent>` and `agentd.trigger=<name>`, so
  `GET /v1/sessions?label=agentd.trigger=daily-run` lists the runs, and the
  stream reports them like any other session.
- **`enabled: false`**, or removing the trigger in a new push, stops it.
- A trigger fires once per scheduled time, also across leader changes. A
  newly pushed trigger never fires for a time before it existed. After an
  outage, or while its namespace is closed, it fires the latest missed time
  once, not every missed one.
- Only `schedule` triggers run in `agentd`. Webhook, GitHub and MCP event
  triggers need a controller to receive their events; a definition may still
  carry them for one. `channel` and `target` are a controller's and are
  ignored. A definition whose schedule trigger `agentd` cannot run (a bad cron
  or timezone, no `message`, a saved-script run) is refused at push with
  `400`.
- Triggers start once the directory shard has finalized protocol 6. A
  cluster finalizes each protocol version on its own 30 minutes after every
  member runs a build that has it; `POST /v1/shards/{shard}/protocol/finalize`
  with `{"version": n}` does it now, one version at a time.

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

- **Source**: `value` (stored encrypted under the namespace's data key), `env`
  (an environment variable read on the executor; requires `--env-secrets`), or
  `resolve: {"ref": "..."}` (fetched from your `AGENTD_RESOLVER_URL`; requires
  `--allow-secret-resolver`). The encrypted record authenticates its source
  type.
- **`connection`**: `{"id", "kind", "settings", "refresh": "agentd" | "controller"}`
  makes the secret a connection's token (an MCP server or app grant). With
  `refresh: "controller"`, your controller refreshes it and puts it again;
  with `"agentd"`, `agentd` refreshes it and reports the new value sealed with
  the namespace's key on the stream. A secret has a `bind` or a `connection`,
  not both.
- **`bind.model`**: provider name agents reference in `model.provider`.
- **`provider_type`**: driver name when `bind.model` is not a built-in driver
  (`openai`, `anthropic`, `openrouter`, `gemini`, `mistral`, ...); `base_url`
  and `api` configure OpenAI-compatible endpoints.

| Route | Scope |
| --- | --- |
| `PUT`, `DELETE /v1/namespaces/{ns}/secrets/{name}` | The namespace |
| `PUT`, `DELETE /v1/namespaces/{ns}/agents/{agent}/secrets/{name}` | One agent's sessions |
| `PUT`, `DELETE /v1/sessions/{session}/secrets/{name}` | One session |
| `GET /v1/namespaces/{ns}/secrets` | Lists secret names and revisions; values are never returned. |

`/v1/secrets/...` and `/v1/agents/{agent}/secrets/...` are the same for the
default namespace. `PUT` returns `{"name", "scope", "revision"}`. A turn picks
the narrowest key bound to its provider: session, then agent, then namespace.

## Settings

Values every session of a namespace reads at its next turn, such as tool
approval rules. `PUT /v1/namespaces/{ns}/settings/{key}` with a JSON body sets
one, `GET` reads it, `DELETE` removes it, `GET /v1/namespaces/{ns}/settings`
lists them. The `runtime` key holds the runtime policy (approval rules, egress,
helper models, web search).

## Sessions

| Route | Behavior |
| --- | --- |
| `POST /v1/namespaces/{ns}/sessions` | Create a session: `{"agent_id": "...", "labels": {...}}`, or `{"agent": <definition>, "labels": {...}}` for a one-off agent. Optional: `id` (your id for it; creating again is a no-op), `initial_files`, `owner`, `shard` (place it on that shard; unset, agentd picks one). `?dry_run=true` checks the create and changes nothing. Returns the session with its `id`. |
| `GET /v1/namespaces/{ns}/sessions?label=k=v&limit=n` | List the namespace's sessions matching every `label`, newest first (`limit` up to 1000, default 100). |
| `POST /v1/sessions` | The same; in the default namespace unless the body names `"namespace"`. |
| `GET /v1/sessions?label=k=v&limit=n` | List sessions of every namespace. Each carries its `namespace`. |
| `GET /v1/sessions/{session}` | Get session details. |
| `POST /v1/sessions/{session}/messages` | Send `{"text": "..."}`. `?wait=true` blocks until the turn finishes and returns its status and output. A turn blocked by policy returns `status: "failed"` with its reason. In a closed namespace the message is kept and its turn starts when the namespace opens again. |
| `GET /v1/sessions/{session}/messages` | List messages in the session. |
| `GET /v1/sessions/{session}/events` | List session events (`?since_id=` to resume). |
| `GET /v1/sessions/{session}/sse` | Stream session events as Server-Sent Events. |
| `POST /v1/sessions/{session}/cancel` | Cancel the running turn. |
| `POST /v1/sessions/{session}/tool-approvals` | Answer tool calls waiting for approval. |
| `GET /v1/sessions/{session}/permission-requests` | List what the paused turn asks a person to [allow](/capabilities/permissions/). |
| `POST /v1/sessions/{session}/permission-requests/{request}/answer` | Answer one: `{"decision": "allow", "scope": "chat"}`, or `{"decision": "deny", "note": "..."}`. Others stay open. |
| `GET /v1/sessions/{session}/grants` | List what people allowed for this session. |
| `DELETE /v1/sessions/{session}/grants/{grant}` | Take one back. It counts from the next call. |
| `POST /v1/sessions/{session}/tool-results` | Return results for `client_side` tool calls. |
| `GET`, `PUT`, `DELETE /v1/sessions/{session}/storage/values/{key}` | Read, set (`{"value": "..."}`, up to 256 KiB), or delete one string value in the session's key-value storage. Missing keys return `404`. Session secrets stay on `/secrets/{name}` and are never returned here. |
| `POST /v1/namespaces/{ns}/sessions/{session}/commands/{command}` | A controller's session command (seed messages, record, files, databases, model, definition, schedules). |
| `GET /v1/namespaces/{ns}/sessions/{session}/reads/{read}` | A controller's session read (events, log, trace, cost, schedules, ...). |
| `GET /v1/namespaces/{ns}/sessions/{session}/history` | The session's events by stream pointer, for a controller that keeps its own copy. |
| `GET /v1/namespaces/{ns}/sessions/{session}/sse` | The session's events after `after_sequence`, then live, as Server-Sent Events. |

Labels are fixed at creation. `agentd` automatically adds `agentd.agent` (the
agent id) and refuses any other `agentd.` label name.

Session detail (`GET /v1/sessions/{session}`) and `?wait=true` responses include
`"api_version": "v1"`. Existing diagnostic fields keep their names, and the
public JSON schema is versioned separately from internal cell storage types.

## Event stream (`/v1/stream`)

`GET /v1/stream` is one chronological feed of everything happening across your
`agentd` deployment (session events, token usage and dollar cost, session
summaries, and agent updates). It returns `{"data": [records], "cursor": "..."}`.

| Parameter | Meaning |
| --- | --- |
| `after` | Cursor from an earlier response: returns only newer records, each once. Omit to start from the oldest retained record. |
| `wait` | Long-poll up to 30 seconds when no new records are available yet. |
| `namespace` | Only that namespace's records. |
| `shard` | Only that shard's records (`0`, `1`, ...); repeat for several. A controller with several instances gives each its own shards, so every record is read once. |
| `label` | `name=value`; repeat to require multiple labels. |
| `type` | Record kind (`Usage`, `Session`, `Event`, ...) or session event type (`turn.completed`); repeat for multiple filters. |
| `limit` | Upper record limit per page (default 500, max 5000). Byte and scan budgets can return a shorter page. |
| `events` | `inline` (default) expands session event pointers into the events; `pointers` leaves them as pointers, for a controller that reads history separately. |
| `health` | `inline` (default) or `references-v1` to receive typed population references for oversized Health records. |

`GET /v1/stream/shards` returns `{"shards": [0, 1, ...]}`, the shards this
`agentd` has now. A controller with several instances leases each shard to one
instance and reads it with `?shard=`; shards an operator adds show up here.

Send `Accept: text/event-stream` to receive the same feed as Server-Sent Events
with each record's cursor as the SSE `id`, so reconnecting with `Last-Event-ID`
resumes cleanly.

Each record carries `type`, `shard` (cell id), `incarnation`, `index`, and
`ordinal` (its position), `namespace`, `at_unix_ms`, the session's `labels`, and
kind-specific fields. Cursors older than the retention window return `410 Gone`:
30 days by default, set with `AGENTD_STREAM_RETENTION_DAYS` (`0` keeps the
archive for good, for a controller that replays its feed from it).

Continue from the returned cursor even when a filtered page is empty: the server
may have advanced past records that do not match your filters. Large event-pointer
expansions remain pointers when they cannot fit the response budget; the server
does not return a partial event range as if it were complete.

Health records normally keep their existing inline `orgs` array. A large
population above the inline budget returns `413 Payload Too Large` with directions
to retry using `?health=references-v1`; the refused record does not advance the
cursor. If it is encountered after SSE headers were sent, an `error` event carries
`health_population_reference_required` without an event id, then closes the stream.
Reconnect from the last delivered cursor with the reference mode enabled.

In reference mode, the oversized record has the distinct type
`HealthPopulationReferenceV1`, its original primary position and global metrics,
and a `population` descriptor. It does not masquerade as a Health record with an
empty population. The descriptor identifies its shard source, incarnation, index,
ordinal, org count, population digest, and a relative `population_url`.

Follow that URL using the same install credential in the Authorization header.
`GET /v1/stream/health-population` returns one bounded `HealthPopulationPageV1`:
up to 1,024 org rows, the unchanged primary identity and population digest, the
part's digest, and `next_part` (null at the end). Replace the URL's `part` value
with `next_part` to continue. These part numbers do not create new feed ordinals
or repeat the primary Health counters. Reference pages require the install's
normal API-key, mTLS or admin-JWT authorization; no credential appears in the URL.
References expire with archive retention and return `410 Gone` when trimmed.


## Health

`GET /health` returns `ok` without credentials.

## Inspection

Read-only cluster inspection routes check cell health, session placement, and
in-progress session moves using your normal API credentials (keeping the
internal cluster token on the server). Add `?json=true` for JSON instead of
formatted text:

- `GET /v1/inspect/shards`: status, leader, memory, and lag of every cell (shard)
- `GET /v1/inspect/session/{id}`: which cell owns a session and its current state
- `GET /v1/inspect/moves`: sessions currently moving between cells

```bash
agentd inspect --url https://agentd.example.com --api-key "$AGENTD_API_KEY" shards
```
