---
type: Specification
title: "API Specification"
description: "HTTP API endpoints, error handling."
tags:
  - everruns
  - execution
---
# API Specification

## Abstract

This document defines the HTTP API endpoints for Everruns v0.2.0 (M2).

## AI-Friendly API

The API is designed for both humans and LLM agents (hosted, OpenAPI tool
callers, MCP, A2A). Six guidelines guide every endpoint:

1. **Semantic operations**: business-intent endpoints with a stable
   `operationId` on every `#[utoipa::path]`. utoipa auto-derives the
   operationId from the handler fn name; the convention is lower_snake_case
   matching the corresponding domain command name (e.g. `create_agent`),
   which keeps the OpenAPI tool catalog aligned with the MCP `execute`
   builtin set. `crates/server/tests/openapi/coverage_test.rs` enforces
   that every annotated handler is registered in `openapi::ApiDoc` and
   that every operationId is snake_case.
2. **Self-sufficient OpenAPI**: every operation, schema, and field carries
   a `description` (and ideally an `example` for non-trivial fields) so
   agents can do "preflight thinking" from the spec alone.
   `crates/server/tests/openapi/descriptions_test.rs` enforces ratcheting
   coverage floors, each merge can only raise the percentage, never lower
   it.
3. **Domain language**: concepts from [`concepts.md`](../foundations/concepts.md) used
   consistently in field names and descriptions.
4. **Actionable errors**: [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)
   *Problem Details* with stable `code`, `allowed_actions`, and
   `retry_after_seconds`.
5. **Hypermedia**: `self_url` / `view_url` on every entity; `config`
   endpoints advertise allowed actions; enums backed by list endpoints.
6. **Human representations**: system IDs (`agent_…`, `sess_…`, see
   [`id-schema.md`](../foundations/id-schema.md)) kept distinct from display fields
   (`name`, `title`, `display_name`).

Background and rationale: ["Towards AI-Friendly Web APIs"](https://chaliy.name/blog/towards-ai-friendly-web-apis/).

## Requirements

### Routing Layout

The backend exposes four top-level route groups:

- `/api/*`, REST API routes, including auth and SSE
- `/oauth/*`, MCP OAuth 2.1 endpoints (authorize, token, register)
- `/mcp`, MCP JSON-RPC endpoint
- `/.well-known/*`, public metadata and discovery endpoints

Operational endpoints stay at the server root:

- `/health`
- `/api-doc/openapi.json`

### Base URL

The Platform REST API is mounted at `/api/v1/platform/`. This includes
console authentication, organization-scoped resources, operator access to
sessions, and global operations. The namespace does not grant platform-admin
permissions; every route retains its existing authorization and PAT scopes.

Agent Execution API, AG-UI and A2A channel URLs remain under
`/api/v1/channels/` (and their existing aliases). Runtime self-service, public
assets/shares, inbound webhooks, and registered OAuth callbacks keep their
existing URLs. agentd's cluster-internal `/install/v1` routes and injected MCP endpoints are separate
protocols, not Platform REST APIs.

The edge continues routing Platform session operations to the owning data
plane. A Platform API path does not require execution in the control plane.
The edge translates only the downstream path to agentd's native session API;
standalone agentd and serve retain their native wire API.

Legacy management URLs under `/api/v1/` remain supported as compatibility
aliases. They invoke the same handlers, authorization, PAT scopes and rate-limit
buckets as canonical requests, without HTTP redirects. Responses carry the
RFC 9745 `Deprecation` date December 22, 2026 (America/Chicago), plus `Link`
headers for the successor URL and migration guide. That date starts deprecation;
it does not automatically disable the aliases, and no removal date is scheduled.

New CLI and Platform SDK clients use the canonical namespace. Existing released
clients remain supported through the aliases, including the published SDK
compatibility cohorts. The schema and generated resource links advertise the
canonical paths. Embedders declare their own namespaces and preserved public
receivers through `ServerAppBuilder::legacy_api_paths`.

CLI commands, self-hosted launcher sign-in and published-image smoke checks probe public
authentication configuration before sending credentials. They prefer canonical
management URLs and select legacy routes only when the older image lacks that
namespace. Denials and server errors do not trigger fallback; credential requests
and writes are never retried across namespaces.

### Reverse Proxy Contract

Production and local reverse proxies must preserve this route split:

- forward `/api/*` to the backend unchanged
- forward `/oauth/*` to the backend unchanged
- forward `/mcp` to the backend unchanged
- forward `/.well-known/*` to the backend unchanged
- forward all other browser routes to the UI

SSE responses under `/api/*` must disable proxy buffering.

### Health

| Method | Path | Description |
|--------|------|-------------|
| GET | `/health` | Server health check (includes version and runner mode) |

### MCP Endpoint

| Method | Path | Description |
|--------|------|-------------|
| POST | `/mcp` | MCP server (Streamable HTTP transport, JSON-RPC 2.0) |

Exposes Everruns as an MCP server. Tier 1 tools (`agent_run`, `session_send_message`, `session_get_status`) handle the agent conversation loop via direct service calls. Tier 2 tools (`discover`, `query`, `execute`) are backed by a bashkit `ScriptedTool`: `query` exposes the read-only subset of API operations, while `execute` exposes the full catalog including writes. Run `discover --categories` to list them. See `crates/server/src/api/mcp_endpoint/mod.rs` for implementation.

### Well-Known Endpoints

| Method | Path | Description |
|--------|------|-------------|
| GET | `/.well-known/oauth-authorization-server` | MCP OAuth authorization server metadata |
| GET | `/.well-known/http-message-signatures-directory` | Bot auth signing key directory |

### Authentication

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/v1/platform/auth/config` | Get authentication configuration |
| POST | `/api/v1/platform/auth/login` | Login with email/password |
| POST | `/api/v1/platform/auth/register` | Register new user |
| POST | `/api/v1/platform/auth/refresh` | Refresh access token |
| POST | `/api/v1/platform/auth/logout` | Logout (clear cookies) |
| GET | `/api/v1/platform/auth/oauth/{provider}` | Redirect to OAuth provider |
| GET | `/api/v1/auth/callback/{provider}` | OAuth callback |
| GET | `/api/v1/platform/auth/me` | Get current user info |
| GET | `/api/v1/platform/auth/personal-access-tokens` | List user's personal access tokens |
| POST | `/api/v1/platform/auth/personal-access-tokens` | Create personal access token |
| DELETE | `/api/v1/platform/auth/personal-access-tokens/{token_id}` | Delete personal access token |

See [authentication.md](../security/authentication.md) for full authentication specification.

### Organizations

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/orgs` | List organizations for current user |
| POST | `/v1/platform/orgs` | Create organization |
| GET | `/v1/platform/orgs/{org}` | Get organization details |
| PATCH | `/v1/platform/orgs/{org}` | Update organization name and harness defaults |

Organization details include two org-scoped harness settings:
- `default_harness_id` - the harness the UI should preselect for normal new-session flows
- `base_harness_id` - the harness used when `POST /v1/platform/sessions` omits `harness_id`

New organizations initialize these to the built-in `Conversation` and `Base` harnesses respectively. Initialization fills missing values but does not overwrite user-selected values.

### Agents

Earlier agent configurations are entity history revisions (`/v1/platform/history/{agent_id}`, see
[Change Reasons and Manager Context](change-reasons-and-manager-context.md)); agents have no
versions of their own.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/agents` | Create agent (optional client-supplied `id`) |
| GET | `/v1/platform/agents` | List active agents by default (`include_archived=true` to include archived) |
| GET | `/v1/platform/agents/{id}` | Get agent by ID |
| PUT | `/v1/platform/agents/{id}` | Upsert agent (create 201, update 200) |
| PATCH | `/v1/platform/agents/{id}` | Update agent |
| DELETE | `/v1/platform/agents/{id}` | Archive agent (soft delete) |
| POST | `/v1/platform/agents/{id}/delete` | Dangerous delete of archived agent |
| POST | `/v1/platform/agents/import` | Import agent from file content |
| GET | `/v1/platform/agents/{id}/export` | Export agent as Markdown |
| POST | `/v1/platform/agents/preview` | Preview final agent shape |
| POST | `/v1/platform/agents/{id}/copy` | Copy agent (new ID, "{name} (copy)") |

#### Agent Preview

The preview endpoint computes the final agent shape without persisting anything. Useful for UI to show users what their agent will look like at runtime. Returns `system_prompt` (with capability additions prepended) and `tools` (all tool definitions from enabled capabilities including MCP servers).

**Input Validation:**

All agent create/update/import endpoints enforce input size limits as last-resort protection against abuse. See [models.md](../foundations/models.md#agent) for limit details. Validation failures return `400 Bad Request` with generic message "Input exceeds allowed limits".

### Harnesses

Harnesses define the base environment and capabilities for sessions. See [harness-types.md](../harnesses/harness-types.md) for built-in types.

Harness create/update payloads include optional `parent_harness_id`. When present, preview and runtime resolve the effective harness from parent to child before applying any agent or session layers.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/harnesses` | Create harness |
| GET | `/v1/platform/harnesses` | List active harnesses by default (`include_archived=true` to include archived) |
| GET | `/v1/platform/harnesses/{id}` | Get harness |
| PATCH | `/v1/platform/harnesses/{id}` | Update harness |
| DELETE | `/v1/platform/harnesses/{id}` | Archive harness |
| POST | `/v1/platform/harnesses/{id}/delete` | Dangerous delete of archived harness |
| POST | `/v1/platform/harnesses/{id}/copy` | Copy harness (new ID, "{name} (copy)") |
| POST | `/v1/platform/harnesses/preview` | Preview merged system prompt + tools |

### Building Block Lifecycle API Rules

Applies to agents, harnesses, skills, MCP servers, and apps unless an entity-specific spec overrides it.

- `DELETE /v1/{resource}/{id}` archives the entity. Archive is the default destructive-looking action in UI, but it is not permanent.
- Dangerous delete is a separate explicit endpoint (`POST /v1/{resource}/{id}/delete`) and requires the dangerous permission for that resource.
- Dangerous delete only succeeds from `archived`.
- Detail APIs return archived entities, but return `404` for deleted entities.
- List APIs exclude archived and deleted items by default. `include_archived=true` includes archived items, but deleted items stay hidden.
- Archived or deleted entities cannot be assigned in create/update APIs.
- Archived or deleted entities cannot be edited.
- Historical reference surfaces may still expose the foreign-key ID for a deleted entity so callers can render tombstones such as `<Deleted Harness>`.

### Sessions

Sessions are top-level entities under organizations. Each session has an agent assigned to work in it.

See `knowledge/operations/localization.md` for locale/timezone precedence and execution-context rules.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/sessions` | Create session |
| GET | `/v1/platform/sessions` | List sessions (paginated) |
| GET | `/v1/platform/sessions/{session_id}` | Get session |
| PATCH | `/v1/platform/sessions/{session_id}` | Update session |
| DELETE | `/v1/platform/sessions/{session_id}` | Delete session |
| POST | `/v1/platform/sessions/{session_id}/cancel` | Cancel current turn |

#### Create Session

For the complete request/response schemas, run `./scripts/export-openapi.sh` or see the generated OpenAPI spec.

Key design decisions for session creation:

- `harness_id` optional, defaults to the organization's `base_harness_id` (built-in `Base` harness for new orgs).
- `agent_id` optional, specifies which agent works in this session.
- `locale` / `timezone`, persisted on the session; `locale` for agent responses and regional formatting, `timezone` (IANA) as durable fallback for unattended/scheduled turns.
- `capabilities`, **additive** to agent capabilities (agent applied first, session applied after). Enables temporarily extending an agent without modifying its configuration.
- `hints`, session-level client hints (generic key-value pairs). Unknown keys ignored. Per-message `controls.hints` override session hints key-by-key (shallow merge). Resolution: `effective_hints = session.hints ∪ message.controls.hints` (message wins). See [client-hints.md](../runtime-resources/client-hints.md).

#### Session and Turn Limits (EVE-508)

`POST /sessions` and `POST /sessions/{id}/messages` enforce per-org concurrency caps, returning HTTP 400 on violation. Defaults are generous to avoid throttling legitimate long-horizon agentic workloads.

- **Concurrent sessions**: at most `ORG_MAX_CONCURRENT_SESSIONS` (default 10,000) sessions may be in a non-finished state simultaneously. Checked at session creation time.
- **Active turns**: at most `ORG_MAX_ACTIVE_TURNS` (default 1,000) sessions may be actively executing a turn simultaneously. Checked before dispatching turn execution. Error message includes "retry later" to signal the client should back off.

Both limits are injectable via `SessionService::with_caps` / `MessageService::with_caps` for test isolation.

Session creation and any other assignment flow must reject archived or deleted harnesses/agents with a client error. Existing sessions are preserved when dependencies are archived or deleted, but the next execution atom must fail gracefully with a user-visible explanation.

#### Retired: Global Chat Session

`POST /v1/platform/sessions/chat` and its voice sibling `POST /v1/platform/sessions/chat/voice` resolved a per-user
singleton Platform Chat session via tag lookup (`global-chat` + `user:{user_id}`). Both are removed
with EVE-855: a chat thread is an ordinary session created with `POST /v1/platform/sessions` bound to an
agent (EVE-851), which left the singleton without a caller. The Platform Chat harness itself is
unchanged, and sessions already tagged `global-chat` stay readable through the ordinary session
routes.

#### List Sessions

Supports optional filtering by agent:

```
GET /v1/platform/sessions?agent_id=agent_01234567-...
```

Without the `agent_id` query parameter, returns all sessions in the organization.

#### Cancel Turn

Cancels the currently executing turn in a session. This stops the workflow execution and emits appropriate events.

**Request:** No body required.

**Response:** `200 OK` on success, `400 Bad Request` if session is not active.

**Events emitted:**
1. `turn.cancelled` - Immediately when cancel is requested
2. `input.message` - "User requested to cancel the work."
3. `output.message.completed` - "Work was cancelled by user." (emitted by worker when it stops)
4. `session.idled` - When the session transitions to idle (emitted by worker)

The user message is emitted immediately by the API, while the agent message and session.idled events are emitted by the worker after it detects the cancellation and stops execution. This ensures the agent message appears after any in-flight events.

### Messages

Messages store all conversation content (user, agent, tool calls, tool results).

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/sessions/{session_id}/messages` | Create message (triggers workflow) |
| GET | `/v1/platform/sessions/{session_id}/messages` | List messages |

`CreateMessageRequest.metadata.locale` and `CreateMessageRequest.metadata.timezone` are reserved for per-turn execution-context overrides. They take precedence over session and user defaults for the triggered turn only.

`CreateMessageRequest.controls.hints` allows per-message client hint overrides. These are shallow-merged with session-level hints (message wins per key). See the Client Hints section under Create Session.

### Voice

Voice endpoints create short-lived Realtime API connections for an existing
Everruns session, an agent-backed new session, or the singleton Platform Chat
session. The durable Everruns session remains the source of truth; provider
realtime state is ephemeral. See [voice.md](../operations/voice.md).

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/sessions/{session_id}/voice/client-secret` | Create a Voice Connection and mint a browser-safe Realtime client secret |
| POST | `/v1/platform/sessions/{session_id}/voice/calls` | Proxy browser SDP to the Realtime API and return the SDP answer |
| POST | `/v1/platform/sessions/{session_id}/voice/{voice_connection_id}/attach` | Attach a provider call ID after client-secret bootstrap |
| POST | `/v1/platform/sessions/{session_id}/voice/{voice_connection_id}/end` | End a Voice Connection |
| POST | `/v1/platform/agents/{agent_id}/voice/sessions` | Create an agent session and bootstrap voice |

Voice endpoints are gated by the `voice` feature flag. V1 supports OpenAI
`gpt-realtime-2` with WebRTC. Standard provider API keys stay server-side;
browser clients receive either an SDP answer from the Everruns proxy or a
short-lived provider client secret.

### Images

Org-scoped image storage for message attachments. Images are stored with optional session metadata.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/v1/platform/images` | Upload image (multipart/form-data) |
| GET | `/v1/platform/images` | List images (paginated) |
| GET | `/v1/platform/images/{id}` | Get image data |
| GET | `/v1/platform/images/{id}/thumbnail` | Get thumbnail (200x200 max) |
| DELETE | `/v1/platform/images/{id}` | Delete image |

For the complete request/response schemas, run `./scripts/export-openapi.sh` or see the generated OpenAPI spec.

**Constraints:**
- Maximum file size: 100MB (request body limit: 101MB including multipart overhead)
- Allowed types: image/png, image/jpeg, image/gif, image/webp
- Thumbnails generated automatically (max 200x200 pixels)

**Usage in Messages:** Images can be attached using the `image_file` content part type. The system automatically resolves `image_file` references and converts them to the provider-specific format (OpenAI Vision or Anthropic Vision).

### Session Filesystem

Virtual filesystem scoped to each session. See [workspace.md](../runtime-resources/workspace.md) for full specification.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/sessions/{session_id}/fs` | List root directory |
| GET | `/v1/platform/sessions/{session_id}/fs/{path}` | Read file or list directory; `Accept: application/octet-stream` returns raw file bytes |
| POST | `/v1/platform/sessions/{session_id}/fs/{path}` | Create file or directory |
| PUT | `/v1/platform/sessions/{session_id}/fs/{path}` | Update file content |
| DELETE | `/v1/platform/sessions/{session_id}/fs/{path}` | Delete file |
| DELETE | `/v1/platform/sessions/{session_id}/fs/{path}?recursive=true` | Delete directory recursively |
| GET | `/v1/platform/sessions/{session_id}/fs/_/download/{path}` | Download raw file bytes |
| POST | `/v1/platform/sessions/{session_id}/fs/_/stat` | Get file metadata |
| POST | `/v1/platform/sessions/{session_id}/fs/_/move` | Move/rename file |
| POST | `/v1/platform/sessions/{session_id}/fs/_/copy` | Copy file |
| POST | `/v1/platform/sessions/{session_id}/fs/_/grep` | Search files by content |

**Note:** Paths starting with `_` are reserved for system actions and cannot be used for file creation or updates.

### Events

Server-Sent Events (SSE) for real-time UI updates and event listing.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/sessions/{session_id}/sse` | Stream events (SSE) |
| GET | `/v1/platform/sessions/{session_id}/events` | List events (JSON) |

**Query Parameters** (both endpoints):

| Parameter | Type | Description |
|-----------|------|-------------|
| `since_id` | EventId | Resume after this event ID |
| `types` | string[] | Positive filter: only return matching event types. Empty = all. Repeated key format: `?types=a&types=b` |
| `exclude` | string[] | Negative filter: remove matching event types. Applied after `types`. Repeated key format: `?exclude=a&exclude=b` |

When both `types` and `exclude` are provided, `types` narrows first, then `exclude` removes from that set. Both accept only known event types (max 25 per parameter). See [events.md](events.md) for full filtering semantics.

**Pagination Parameters** (list endpoint only):

| Parameter | Type | Description |
|-----------|------|-------------|
| `limit` | integer (1-1000) | Max events to return. Enables backward pagination (last N events). |
| `before_sequence` | integer | Cursor: only return events with sequence < this value. Requires `limit`. |

When `limit` is provided:
- Returns the last N events (oldest→newest within batch)
- Response includes `X-Total-Count` header with count of non-delta events
- Turn boundary snapping: batch start snaps to nearest `turn.started` event
- Without `limit`, all events are returned (backward compatible)

### LLM Provider Configuration

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/providers` | List providers |
| POST | `/v1/platform/providers` | Create provider |
| GET | `/v1/platform/providers/{id}` | Get provider |
| PATCH | `/v1/platform/providers/{id}` | Update provider (API key, base URL) |
| DELETE | `/v1/platform/providers/{id}` | Delete provider |
| POST | `/v1/platform/providers/{id}/sync-models` | Sync models from provider API |
| GET | `/v1/platform/providers/{id}/models` | List models for provider |
| POST | `/v1/platform/providers/{id}/models` | Create model for provider |
| GET | `/v1/platform/models` | List all models |
| GET | `/v1/platform/models/{id}` | Get model |
| PATCH | `/v1/platform/models/{id}` | Update model, including provider assignment |
| DELETE | `/v1/platform/models/{id}` | Delete model |

#### Model Sync

The sync endpoint discovers available models from a provider's API. Returns `"status": "success"` with created/updated/stale counts, or `"status": "not_supported"` for providers with unsupported custom base URLs or providers that don't support model listing.

#### List Models Query Parameters

`GET /v1/platform/models` supports:
- `source` - Filter by source: `manual`, `discovered`, `predefined`
- `include_stale` - Include stale models (default: `true`)
- `favorites_only` - Only return favorites (default: `false`)

### User Connections

User-scoped external service accounts (e.g., GitHub) for repo access. See [user-connections.md](../integrations/user-connections.md) for full specification.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/user/connections` | List user's connected accounts |
| DELETE | `/v1/platform/user/connections/{provider}` | Disconnect (delete stored token) |
| GET | `/v1/platform/user/connections/github/authorize` | Start GitHub OAuth flow |
| GET | `/v1/user/connections/github/callback` | GitHub OAuth callback |

### Users

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/users` | List users in current organization (supports `?search=` query) |
| PATCH | `/v1/platform/users/me` | Update current user's profile (`name`, `locale`, `timezone`). |
| DELETE | `/v1/platform/users/me` | Delete current user's account and all associated data |
| GET | `/v1/platform/users/me/export` | Export current user's data (GDPR data portability) |
| POST | `/v1/platform/users/me/switch-org` | Switch current organization context |

`PATCH /v1/platform/users/me` should use patch semantics:
- `name`: optional display name
- `locale`: optional BCP 47 locale
- `timezone`: optional IANA timezone

These values are durable user defaults. They do not override explicit per-message or per-request execution context.

### Agent Capabilities

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/capabilities` | List available capabilities |
| POST | `/v1/platform/capabilities` | Create a persisted declarative capability |
| GET | `/v1/platform/capabilities/{capability_id}` | Get capability details |
| GET | `/v1/platform/capabilities/declarative/config` | Declarative capability policy results for UI gating |
| GET | `/v1/platform/capabilities/declarative` | List persisted declarative capability resources |
| GET | `/v1/platform/capabilities/declarative/{public_id}` | Get a persisted declarative capability resource |
| PATCH | `/v1/platform/capabilities/declarative/{public_id}` | Update a persisted declarative capability resource |
| DELETE | `/v1/platform/capabilities/declarative/{public_id}` | Archive a persisted declarative capability resource |
| POST | `/v1/platform/capabilities/declarative/{public_id}/delete` | Permanently delete an archived declarative capability resource |

Capabilities are modular functionality units that can be enabled on agents. They provide:
- **Tool groups**: Sets of related tools (e.g., `session_file_system` provides read/write/grep tools)
- **System prompt additions**: Context injected into the agent's prompt
- **Documentation**: User-facing descriptions of what the capability provides

For the complete request/response schemas, run `./scripts/export-openapi.sh` or see the generated OpenAPI spec. Note: the `/v1/platform/capabilities` endpoint uses `items` instead of `data` for historical reasons.

### API Documentation

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api-doc/openapi.json` | OpenAPI specification |

### OpenAPI Spec Generation

The OpenAPI spec is generated from Rust code using `utoipa` derive macros.

#### Export Binary

A standalone binary generates the spec without running the full server:

```bash
# Generate spec to stdout
cargo run --bin export-openapi

# Or use the convenience script
./scripts/export-openapi.sh
```

The binary is useful for:
- CI/CD pipelines that need the spec without running services
- Documentation builds (e.g., Astro Starlight with starlight-openapi)
- Static spec export for external tools

#### Implementation

The spec is defined in `crates/server/src/openapi/mod.rs` using `utoipa` derive macros on the `ApiDoc` struct.

### Durable Execution Admin

Platform-user endpoints for monitoring and managing the durable execution engine.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/v1/platform/durable/config` | Durable policy results for UI gating |
| GET | `/v1/platform/durable/workers` | List registered workers |
| POST | `/v1/platform/durable/workers/{id}/drain` | Drain worker (stop accepting tasks) |
| POST | `/v1/platform/durable/workers/{id}/resume` | Resume draining worker |
| GET | `/v1/platform/durable/workflows` | List workflows |
| GET | `/v1/platform/durable/workflows/{id}` | Get workflow details |
| GET | `/v1/platform/durable/workflows/{id}/events` | Get workflow event history |
| GET | `/v1/platform/durable/tasks` | List task queue |
| POST | `/v1/platform/durable/tasks` | Enqueue standalone task (generic queue) |
| GET | `/v1/platform/durable/metrics/timeseries` | Get metrics time series (ring buffer) |
| GET | `/v1/platform/durable/dlq` | List dead letter queue |
| GET | `/v1/platform/durable/circuit-breakers` | List circuit breakers |

### Response Formats

All endpoints return JSON. Event streaming uses Server-Sent Events (SSE) with `text/event-stream` content type.

### Pagination

Endpoints that return lists support pagination via query parameters:

| Parameter | Type | Default | Max | Description |
|-----------|------|---------|-----|-------------|
| `offset` | integer | 0 | - | Number of items to skip |
| `limit` | integer | 20 | 100 | Maximum items to return |

**Paginated Response Format:** `{ "data": [...], "total": N, "offset": N, "limit": N }`

**Endpoints with Pagination:**

| Endpoint | Default Limit | Notes |
|----------|---------------|-------|
| `GET /v1/platform/sessions` | 20 | Ordered by `created_at DESC`, optional `agent_id` filter |

**Non-Paginated List Endpoints:**

These endpoints return all items wrapped in `{"data": [...], "total": N}`:
- `GET /v1/platform/agents` - Returns all agents
- `GET /v1/platform/sessions/{session_id}/messages` - Returns all messages
- `GET /v1/platform/sessions/{session_id}/events` - Returns all events (supports optional `limit`/`before_sequence` pagination)
- `GET /v1/platform/providers` - Returns all providers
- `GET /v1/platform/models` - Returns all models
- `GET /v1/platform/durable/workers` - Returns all workers
- `GET /v1/platform/durable/workflows` - Returns all workflows
- `GET /v1/platform/durable/workflows/{id}/events` - Returns workflow events
- `GET /v1/platform/durable/tasks` - Returns all tasks
- `GET /v1/platform/durable/metrics/timeseries` - Returns metrics ring buffer (max 360 points)
- `GET /v1/platform/durable/dlq` - Returns all DLQ entries
- `GET /v1/platform/durable/circuit-breakers` - Returns all circuit breakers
- `GET /v1/platform/user/connections` - Returns all user connections (array, no wrapper)

**Exception:** The `/v1/platform/capabilities` endpoint uses `items` instead of `data` for historical reasons.

### Search

All entity list endpoints support an optional `?search=` query parameter for tokenized multi-word search across name and description fields.

**Behavior:**
- The query is split on whitespace into tokens; each token must match somewhere in the concatenated searchable fields (case-insensitive).
- Example: `?search=customer+bot` matches an agent named "Customer Support Bot" because both "customer" and "bot" appear.
- Tokens are capped at 8 to prevent performance degradation from excessively long queries (e.g. pasting a poem).
- LIKE wildcards (`%`, `_`, `\`) in user input are escaped so they are treated as literal characters.
- Empty or whitespace-only search values are treated as no filter.

**Supported endpoints:**

| Endpoint | Fields searched |
|----------|---------------|
| `GET /v1/platform/agents?search=` | `name`, `description` |
| `GET /v1/platform/sessions?search=` | `title` |
| `GET /v1/platform/harnesses?search=` | `name`, `description` |
| `GET /v1/platform/skills?search=` | `name`, `description` |
| `GET /v1/platform/mcp-servers?search=` | `name`, `description` |

**Convention:** When adding new entity types, always include `?search=` support on the list endpoint. Search should match against `name` and `description` at minimum (case-insensitive, tokenized). Empty or whitespace-only search values are treated as no filter.

### Resource Config Endpoints

Each resource exposes a config endpoint returning `ResourceConfigResponse` with the caller's evaluated policy results. UI uses these on load to show/hide controls.

```
GET /v1/{resource}/config → ResourceConfigResponse
```

| Endpoint | Description |
|----------|-------------|
| `GET /v1/platform/harnesses/config` | Harness policies |
| `GET /v1/platform/agents/config` | Agent policies |
| `GET /v1/platform/sessions/config` | Session policies |
| `GET /v1/platform/mcp-servers/config` | MCP server policies |
| `GET /v1/platform/providers/config` | LLM provider policies |
| `GET /v1/platform/models/config` | LLM model policies |
| `GET /v1/platform/skills/config` | Skill policies |

See `knowledge/security/permissions.md` for the full policy model, `ResourceConfigResponse` details, and response format.

### Rate Limiting

Global per-IP rate limiting applies to all `/v1` API routes (excluding `/health` and `/metrics`), including unauthenticated endpoints. See `crates/server/src/auth/rate_limit.rs` for implementation.

| Scope | Default Limit | Configured By |
|-------|---------------|---------------|
| Global API | 1200 req/min per IP | env: `RATE_LIMIT_API_REQUESTS_PER_MINUTE` |
| Login | 10 req/min per IP |, |
| Register | 5 req/min per IP |, |
| Token refresh | 30 req/min per IP |, |
| AG-UI per-endpoint | configurable per endpoint, no default | endpoint config: `AgUiChannelConfig.rate_limit_per_minute` |

Set `RATE_LIMIT_API_REQUESTS_PER_MINUTE=0` to disable global API rate limiting. Auth endpoint limits are not configurable. Returns `429 Too Many Requests` when exceeded.

The AG-UI per-endpoint cap applies to canonical and compatibility routes and is configured via `AgUiChannelConfig.rate_limit_per_minute`. It is keyed by endpoint identity and client IP and applied in addition to the global API cap. Set to `0` or omit to disable the endpoint cap; values above 1,000,000 are rejected at write time. Distributed deployments share counters via Valkey when `VALKEY_URL` is set; otherwise enforcement is per-instance.

### Resource Limits

Configurable limits on resource creation. See `crates/server/src/server.rs` for `ResourceLimitsConfig`.

| Resource | Default | Env Var |
|----------|---------|---------|
| Orgs per user | 5 | `RESOURCE_LIMIT_MAX_ORGS_PER_USER` |
| Members per org | 50 | `RESOURCE_LIMIT_MAX_MEMBERS_PER_ORG` |
| Personal access tokens per user | 25 | `RESOURCE_LIMIT_MAX_PERSONAL_ACCESS_TOKENS_PER_USER` |
| Harnesses per org | 50 | `RESOURCE_LIMIT_MAX_HARNESSES_PER_ORG` |

Returns `409 Conflict` when a limit is exceeded. Harness counts
exclude soft-deleted rows. Built-in harnesses are excluded from the harness cap.

Session creation has a per-organization allowance for each UTC calendar month.
Owners and admins can change it under Settings → Limits or through the
[organization update request](../../crates/server/src/domains/organizations/types.rs).
The default is 10,000 and the hard maximum is 100,000. New sessions share
the same allowance across creation paths. Archiving and deleting sessions keep
their original month's usage. The allowance resets at midnight UTC on the
first day of the next month. The limit is enforced in the
[session insert transaction](../../crates/server/migrations/20261121040243_monthly_session_creation_limits.sql).

Agent creation works the same way, with a default of 500 a month and the same
hard maximum. It replaced a cap on live agents, which short-lived agents
(evaluations, deployment probes) exhausted once archived ones piled up.
Built-in agents never count. The limit is enforced in the
[agent insert transaction](../../crates/server/migrations/20261122001517_monthly_agent_creation_limits.sql).

### Error Responses

Errors follow [RFC 9457 Problem Details](https://www.rfc-editor.org/rfc/rfc9457)
served as `application/problem+json`:

```json
{
  "type": "https://errors.everruns.com/validation/agent-name-too-long",
  "title": "Validation failed",
  "status": 422,
  "detail": "Agent name exceeds the 200-character limit.",
  "instance": "/v1/platform/agents",
  "code": "agent_name_too_long",
  "allowed_actions": [
    { "rel": "retry", "operation_id": "create_agent", "hint": "Shorten 'name' to <= 200 chars." }
  ],
  "retry_after_seconds": null
}
```

Required: `title`, `status`. Optional: `type` (problem-type URI; defaults to
`about:blank` per RFC 9457 when omitted), `detail` (sanitized per
[`public-endpoints.md`](public-endpoints.md)), `code` (stable snake_case),
`allowed_actions[]` (`{rel, operation_id, hint, href?}`),
`retry_after_seconds` (on `429` / transient `503`), `instance` (request path).

Standard HTTP status codes:
- `400` - Bad Request (invalid input)
- `401` - Unauthorized (missing/invalid auth)
- `403` - Forbidden (insufficient permissions)
- `404` - Not Found
- `409` - Conflict (request conflicts with current resource state; e.g., already exists, resource limit exceeded)
- `422` - Unprocessable Entity (validation error)
- `429` - Too Many Requests (rate limited)
- `500` - Internal Server Error

### Error Handling Guidelines

- **Never expose internal error details.** Return generic `500 Internal Server Error` with "Internal server error".
- **Always log server-side:** `tracing::error!()` before returning generic response.
- Only return safe, user-facing messages: "Not found", "Invalid request", "Internal server error".
