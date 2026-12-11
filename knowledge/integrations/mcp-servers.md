---
type: Specification
title: "MCP Server Specification"
description: "MCP client remote server registration, CRUD API, tool naming, execution."
tags:
  - everruns
  - integrations
---
# MCP Server Specification

> Part of the [MCP spec family](mcp.md). This document covers MCP server registration, CRUD API, tool naming, discovery, and execution. For MCP-client support in the in-process runtime (shared core MCP module, HTTP + optional stdio transport, pluggable auth), see [runtime-mcp.md](runtime-mcp.md).

## Abstract

This document defines the data model and API for MCP (Model Context Protocol) servers in Everruns. MCP servers extend agent capabilities by providing external tools through a standardized protocol. MCP servers appear as "virtual capabilities" in the capability system, allowing agents to use MCP tools alongside built-in capabilities.

## Requirements

### McpServer

Configuration for an organization-managed remote MCP server connection. Organization MCP servers are always remote HTTP (Streamable HTTP); stdio is rejected on create/update and is only available to single-tenant runtime/CLI hosts (see [runtime-mcp.md](runtime-mcp.md)).

See `crates/contracts/src/runtime/mcp_server.rs` for the full `McpServer` struct definition.

**Input Validation Limits:**

| Field | Max Size | Notes |
|-------|----------|-------|
| `name` | 255 chars | Must be unique per organization among live (`active`/`disabled`) servers, non-empty, snake_case recommended |
| `description` | 10 KB | Optional description |
| `url` | 2 KB | Valid HTTP/HTTPS URL |
| `headers` | 100 entries | Maximum header entries |

### Descriptive metadata presentation

Model-facing tool and server descriptions, tool display titles, and deferred
server descriptions visibly mark the explicit invisible/bidi control set in
[`mcp_metadata.rs`](../../crates/contracts/src/mcp_metadata.rs). Provider request
serialization and tool-search disclosure also project schema title/description
annotations at recognized JSON Schema locations. Canonical registration and
validation schemas, source metadata, identifiers, and invocation values remain
unchanged, including enum/default/const/examples data and opaque extensions.
Joiners, emoji sequences, combining marks, and other script characters are preserved.

This is bounded metadata hygiene, not a prompt-injection defense. The schema pass
is best effort with explicit depth and node limits; excess annotations and unknown
extensions remain unchanged, not trusted. Ordinary malicious text is not filtered.

### Transport Types

Supported transport types:

| Type | Description |
|------|-------------|
| `http` | HTTP-based MCP transport (Streamable HTTP) |
| `stdio` | Local-process transport, runtime/CLI hosts only; rejected by the hosted control plane (see [runtime-mcp.md](runtime-mcp.md)) |

Future transport types (not yet implemented):
- `websocket` - WebSocket-based transport

### Multi-era protocol support

Everruns' MCP **client** speaks three protocol eras over one HTTP code path, so
it interoperates with servers of any era without operator action:

| Version | Status | Connection model |
|---------|--------|------------------|
| `2025-03-26` | Superseded | Stateful: `initialize` handshake, `Mcp-Session-Id` echoed on every request, `notifications/initialized` |
| `2025-06-18` | Superseded | Stateful (as above) |
| `2026-07-28` | Current | Stateless: no handshake; protocol version + client info ride in `_meta` per request; routable headers let edge infra route without parsing the body |

Eras are referred to by version date throughout. Labels like "stable" and "RC"
were used while `2026-07-28` was in review; they outlived their meaning when it
shipped as a final spec, so they survive only as deserialization aliases.

On every request the client emits `_meta` and the SEP-2243 routable headers
(`MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`). These are additive and
ignored by 2025-era servers, so the same request shape works across all eras.
`_meta` carries what the `initialize` handshake used to negotiate once per
connection:

| `_meta` key | Value |
|---|---|
| `io.modelcontextprotocol/protocolVersion` | the negotiated version in force for this request |
| `io.modelcontextprotocol/clientInfo` | `{name, version}` |
| `io.modelcontextprotocol/clientCapabilities` | `{}` |

The capabilities object is a real declaration, not a placeholder. `sampling` and
`roots` are always absent: each requires a model or a filesystem view to answer a
request mid-call, which this transport cannot reach. `elicitation` is declared —
in `url` mode only — when the host supplied a consent handler, and absent
otherwise. Under MRTR a server **MUST NOT** ask for an input type the client did
not declare, so an accurate declaration is what stops servers blocking on prompts
nobody can answer.

#### Cacheable list results

A `2026-07-28` server returns `ttlMs` and `cacheScope` on `tools/list`. The
client caches the tool list for exactly the TTL the server declared; a missing,
zero, or negative `ttlMs` means "immediately stale" and is not cached at all, so
2025-era servers behave as before.

`cacheScope` decides the cache key. A `public` result is stored
credential-independently and shared across authorization contexts, which is what
the scope exists to permit. A `private` result, or one with no recognized scope,
the conservative default, keeps the credential hash in its key and therefore
never crosses authorization contexts.

#### Multi round-trip requests (MRTR)

A `2026-07-28` server may answer `tools/call` or `resources/read` with
`resultType: "input_required"` rather than a result. The client handles both
shapes (`crates/core/src/mcp/http/mrtr.rs::resolve_input_required`), following the
[2026-07-28 MRTR contract](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr):

- **No `inputRequests`**: the server only needs the round trip, having stashed
  context in `requestState`. Retry, echoing `requestState` verbatim under a
  *different* JSON-RPC id, since MRTR treats the retry as an independent request.
- **A URL mode `elicitation/create`**: handled, see [URL mode
  elicitation](#url-mode-elicitation) below.
- **A form mode `elicitation/create`**: handled for servers whose
  `elicitation_policy` is `url_and_form`, see [form mode
  elicitation](#form-mode-elicitation) below.
- **Anything else** (sampling, roots): the client declares none of these. Fail
  with an error naming the requested keys rather than returning the empty result
  a caller would misread as success.

Bounded at two rounds (`MAX_INPUT_REQUIRED_ROUNDS`): a server may keep asking,
but each round costs a human interaction and holds the turn open, so looping
would only burn the call timeout.

Resource reads use the same input handlers and per-server elicitation policy
as tool calls. Continuations retain the original method, exact URI, credential,
protocol version and negotiated session; only the JSON-RPC id and round inputs
change. Each round replaces the previous opaque state and input responses.
Resource consent and form answers use a reserved method-and-URI target, so a
read cannot consume another resource's answer or a tool's consent. A tool trying
to elicit under that reserved target fails closed.

A single 60-second deadline covers the HTTP resource request, negotiation,
input handling and all retries. Dropping the read cancels the in-flight future;
there are no background continuation tasks. The free HTTP request helper also
handles state-only resource retries, but declares no input capabilities because
it has no host handlers. Discovery methods still declare no input capabilities.
`prompts/get` MRTR and stdio resource MRTR remain outside this implementation.
These contracts are exercised in
[`resource_read.rs`](../../crates/core/tests/consolidated/mcp/resource_read.rs).

#### URL mode elicitation

A server that needs a secret, a third-party authorization, or a payment must not
ask the client for it. It sends a URL mode `elicitation/create` inside the MRTR
`input_required` result, and the client gets a human to complete the interaction
out of band. Everruns' half:

- **Declared only when answerable.** The host injects a
  `UrlElicitationHandler` (`crates/core/src/mcp/elicitation.rs`); without one the
  client declares no `elicitation` capability and a compliant server cannot ask.
  Unattended runs inject nothing, so a background worker never stalls on a
  prompt nobody can answer.
- **The URL is validated before anyone sees it** (`validate_elicitation_url`):
  `https` only, with loopback `http` allowed for local development, so a consent
  surface is never handed a `javascript:`/`file:`/`data:` URL. The host also
  receives the host name and a Punycode flag so it can highlight the domain and
  warn on ambiguous ones.
- **Never fetched.** The client must not pre-fetch the URL or its metadata, and
  does not.
- **Consent, then retry.** `accept` retries the call with
  `inputResponses: {<key>: {action: "accept"}}` plus the echoed `requestState`;
  the server decides whether the out-of-band interaction finished. `decline` and
  `cancel` end the call with an error naming the host, because there is nothing
  to send that would let the server proceed.

This is 2026-07-28 only. In 2025-era servers elicitation is a server-initiated
request over a server→client stream this transport does not open, so the
handshake declares nothing regardless of host capabilities.

#### How the session hosts answer

A turn cannot block on a browser, so consent is collected across a pause rather
than inside the call. The worker host injects `ConsentingUrlElicitations`
(`crates/core/src/mcp/elicitation.rs`), which answers `accept` only when a human
already consented, and otherwise stands the elicitation down:

1. **First call.** No consent is recorded, so the handler cancels and the
   executor returns a structured tool result (`code:
   "url_elicitation_required"`, carrying `url`, `url_host`, `url_is_punycode`,
   `server`, `tool`, and `retry_tool`) — an expected, user-actionable state
   alongside the existing `credential_required` / `connection_required`
   affordances, never a transport failure.
2. **Pause.** `UrlElicitationHook`
   (`crates/core/src/engine/execution/act_hooks.rs`) recognises that payload, sets
   `waiting_for_url_elicitation`, and emits a synthetic
   `confirm_url_elicitation` client-side tool call. The session parks in
   `waiting_for_tool_results`, reusing the client-side tool machinery
   (`knowledge/execution/client-side-tools.md`).
3. **Consent.** The UI renders the card (`url-elicitation-tool-call.tsx`): the
   full URL with its domain highlighted, a Punycode warning where it applies,
   and no link that opens without a click. Consent is collected in two steps —
   open, then confirm you are done — because the client cannot know when an
   out-of-band interaction finished. Answering `accept` when the tab opens
   resumes the turn too early: the server checks, finds nothing done, and
   elicits again. The decision posts to
   `POST /v1/platform/sessions/{id}/mcp-elicitation-consent`, which reads the server,
   tool and domain back out of the emitted event — the browser does not get to
   say what was consented to — records a `StoredConsent` in session storage on
   an accept, completes the synthetic call, and resumes the turn.

   The decision also goes in as a user turn. A tool result cannot carry it: the
   synthetic call came from the engine, so nothing in the transcript claims that
   tool call and the lone result is dropped before the provider request is
   built. Without the spoken line the model never learns consent was given and
   asks for the link a second time.
4. **Retry.** The model calls the tool again; the server elicits again with a
   fresh `requestState`; this time the handler finds the consent and answers
   `accept`, so the server can check whether the out-of-band interaction
   completed.

Three properties of the consent record matter, all enforced in
`StoredConsent::grant_for` and `SessionElicitationConsents`
(`crates/server/src/worker_runtime/mcp_elicitation_consent.rs`):

- **Single use.** It is deleted before it is honoured, so one consent authorises
  exactly one `accept` and the next elicitation asks again.
- **Bound to the domain the user saw.** A server that elicits `pay.example.com`,
  waits for the click, then elicits somewhere else on the retry gets no reuse of
  the consent.
- **Durable and session-scoped**, because the retry may run in a different
  worker process than the call that asked.
- **Written only by the consent API.** The consent prefix (and form mode's
  answer prefix) is reserved from the model-facing `kv_store` tool and the
  storage listing, like `tool_approval/`, so a model cannot mint its own
  consent (TM-TOOL-034).

Whether the turn pauses at all is a client capability question, so it rides a
session hint: `url_elicitation` (the UI declares it alongside `setup_connection`
at session creation). A client that declares neither — the CLI, an SDK caller —
keeps the older relay behaviour: the turn continues, the elicitation reaches the
user through the tool result, and they re-run the tool themselves. The
in-process runtime host still injects `RelayUrlElicitations` for the same
reason.

Each server's `elicitation_policy` gates this too: `none` stops a configured
server eliciting at all (see below).

#### Form mode elicitation

Answered through `ask_user` for servers that opt in. The design, decisions and
threat model (TM-TOOL-043 through TM-TOOL-047) are in [inbound form mode
elicitation](mcp-form-elicitation.md); the mechanics mirror URL mode: the call
stands down with `form_elicitation_required`, the turn pauses on a question card
attributed to the server, the answer is parked in session storage, and the retry
sends it.

#### `elicitation_policy`

Each server (org-managed `McpServer` and scoped `ScopedMcpServer`) carries an
`elicitation_policy` that decides which elicitation modes the client declares to
it. It is operator configuration; the model cannot widen it.

| Policy | Behavior |
|--------|----------|
| `url` (default) | URL mode only. Omitted from serialized config, so existing configuration is byte-identical. |
| `url_and_form` | URL mode and form mode. |
| `none` | Nothing declared; the server cannot elicit. |

It persists and propagates exactly like `protocol_mode` below (`settings` JSONB,
the embedded `mcpServers` object, `McpServerInfo.elicitation_policy`), and the
same catalog-reference conflict rule applies.

#### `tool_timeout_ms`

How long one `tools/call` may block, per server (org-managed `McpServer` and
scoped `ScopedMcpServer`). Unset means 60 s, the limit every call had before it
was configurable; the accepted range is 1 s to 30 min, checked when config is
written and clamped again in the client so a row written before validation
cannot hold a worker longer. The cap exists because a blocking call holds a
worker for its whole duration: work longer than that belongs in an MCP task,
which the client polls instead of holding open. A task is bounded by its own
wait limit instead (30 min, `TASK_WAIT_LIMIT` in `crates/core/src/mcp/tasks.rs`);
`tool_timeout_ms` then only bounds each request. `timeout` is accepted as an
alias, matching common `mcpServers` config files.

Unlike `elicitation_policy` it is not a trust decision, so an attachment that
references a catalog preset may set its own and otherwise inherits the
catalog's. It persists like `protocol_mode` (`settings` JSONB, the embedded
`mcpServers` object, `McpServerInfo.tool_timeout_ms`). Only `tools/call` uses
it; discovery and resource reads keep their fixed limits. An update request
sends `0` to clear it.

#### `protocol_mode`

Each server (org-managed `McpServer` and scoped `ScopedMcpServer`) carries a
`protocol_mode` policy. It defaults to `auto` and is omitted from serialized
config when `auto`, so existing configuration is byte-identical.

| Mode | Behavior |
|------|----------|
| `auto` (default) | Probe and adapt. Tries the stateless `2026-07-28` path first; on a response that signals the server needs a session (e.g. HTTP 400 mentioning `Mcp-Session-Id`, a "not initialized" JSON-RPC error, or an explicit unsupported/invalid protocol-version rejection), transparently runs the stateful handshake and retries once. The verdict (era + session id) is cached per server for a short TTL so a `tools/list` + `tools/call` pair negotiates once. If the fallback also fails, the error reports both failures. |
| `2025-03-26` | Pin `2025-03-26`; always handshake first. |
| `2025-06-18` | Pin `2025-06-18`; always handshake first. |
| `2026-07-28` | Pin `2026-07-28`; never handshake. |

The pre-release values `legacy`, `stable`, and `rc` still deserialize onto
`2025-03-26`, `2025-06-18`, and `2026-07-28` respectively, so stored config
keeps loading without a migration. They are never emitted.

Pinning exists to work around a server that mis-signals its era; `auto` is
correct for essentially all servers. Layering follows the normal
harness→agent→session last-wins merge, so a session can override an inherited
pin.

Persistence: for org-managed servers `protocol_mode` lives in the existing
`settings` JSONB column (no schema migration); for scoped servers it is part of
the embedded `mcpServers` object and propagates to the worker over gRPC
(`McpServerInfo.protocol_mode`).

Error codes are normalized across eras: `2026-07-28` renumbered the older
MCP-specific `-32002` onto the standard JSON-RPC `-32602`, so the client maps
`-32002 → -32602` before surfacing or classifying an error
(`normalize_mcp_error_code`).

The negotiation engine lives in `everruns-core` (`mcp` feature) (`protocol.rs` for the pure
pieces, `http.rs` for the egress-bound orchestration); see
[runtime-mcp.md](runtime-mcp.md). Server-side adoption of `2026-07-28` on
Everruns' own `/mcp` endpoint (accepting `_meta`/session-less requests, emitting
`ttlMs`/`cacheScope`) is tracked separately in [mcp.md](mcp.md).

### Scoped `mcpServers`

In addition to organization-managed MCP server records, harnesses, agents, and
sessions may embed remote MCP server config directly in a `mcpServers` object.
This is intended for session-local or agent-local MCP wiring without creating an
organization-global MCP server.

The shape matches the remote-server subset of `.mcp.json`:

```json
{
  "mcpServers": {
    "docs": {
      "type": "http",
      "url": "https://example.com/mcp",
      "headers": {
        "Authorization": "Bearer test-token"
      }
    }
  }
}
```

Constraints:
- In the hosted control plane, only remote HTTP scoped servers are accepted; stdio scoped servers are rejected by validation. Single-tenant runtime/CLI hosts may also use stdio (see [runtime-mcp.md](runtime-mcp.md)).
- Names must be unique after Everruns MCP tool-name sanitization.
- URLs use the same SSRF-safe validation as organization-managed MCP servers.
- Scoped servers are not stored as org capabilities and do not appear in org MCP CRUD APIs.
- Scoped headers are literal values; `${ENV}` placeholders are not expanded.

Merge order:
1. Harness `mcpServers`
2. Agent `mcpServers`
3. Session `mcpServers`

Later layers override earlier layers by logical server name.

Runtime behavior:
- Effective scoped servers are resolved before organization-managed MCP servers.
- Scoped tool discovery is live at preview/runtime; there is no persisted org-level cache row.
- Scoped tool names use the same `mcp_{server_name}__{tool_name}` prefixing as org MCP servers.

#### Capability-contributed servers

Each MCP server contributed by a built-in, declarative, or plugin capability
must declare `actsAs`, including the unauthenticated `none` value. The declaration
selects exactly one credential path:

- `none` uses no connection grant and must not use OAuth.
- `service` uses only the current agent identity's grant.
- `user` uses only the invoking user's grant.

`service` and `user` contributions must use OAuth. A missing grant returns the
normal `connection_required` result; resolution never creates an identity or
falls back to a different identity's grant.

Capability contributions are trusted registration output, so they may declare
an inline OAuth server and provider id. This is the only exception to the rule
that explicit harness, agent, and session attachments must use an organization
catalog preset for `service` or `user`. Capability contributions still cannot
reference catalog presets. Explicit scoped entries replace contributed entries
by complete logical server entry, including `actsAs`; one logical name produces
one effective tool prefix.

### Status Values

| Status | Description |
|--------|-------------|
| `active` | Server is enabled and available for use |
| `disabled` | Server is disabled and not used |

### API Endpoints

#### POST /v1/platform/mcp-servers

Create a new MCP server configuration.

**Request Body:**
```json
{
  "name": "atlassian_mcp",
  "description": "Atlassian MCP Server for Jira and Confluence",
  "url": "https://mcp.atlassian.com/v1/mcp",
  "transport_type": "http",
  "api_key": "optional-api-key",
  "headers": {
    "X-Custom-Header": "value"
  }
}
```

**Response:** `201 Created` with McpServer object

#### GET /v1/platform/mcp-servers

List all MCP servers.

**Response:** `200 OK`
```json
{
  "data": [McpServer, ...]
}
```

#### GET /v1/platform/mcp-servers/{server_id}

Get a specific MCP server by ID.

**Response:** `200 OK` with McpServer object, or `404 Not Found`

#### PATCH /v1/platform/mcp-servers/{server_id}

Update an MCP server. Only provided fields are updated.

**Request Body:**
```json
{
  "description": "Updated description",
  "status": "disabled",
  "api_key": "new-api-key"
}
```

**Response:** `200 OK` with updated McpServer object

#### OAuth connection check

An OAuth preset is checked when it is created or switched to OAuth, and again
on `POST /v1/platform/mcp-servers/{server_id}/check-connection` (command
`check_mcp_server_connection`, policy `mcp_server.manage`; the catalog's
**Check again**). The check is the discovery and dynamic client registration
the first sign-in would run, through the same egress, so a host the network
policy blocks is reported when the preset is added rather than halfway through
somebody's login. A successful registration is kept, so the first sign-in
skips it; an already registered preset is checked by fetching its
authorization-server metadata.

- Best effort: saving never fails because of the check. Save waits for it a
  few seconds, then answers; a slower check finishes in the background and
  records its result itself. `create_mcp_server` and `update_mcp_server` are
  therefore not transactional (the check writes on its own connection).
- The result is the response's `connection_check` (OAuth presets only), kept in
  the preset's `settings` JSON: `ready`, `blocked_by_network_policy`,
  `unreachable`, `failed`, or `not_checked`, with `checked_at`, the `host`
  whose request failed, and a short fixed `reason`. Provider bodies and
  upstream messages never reach it; the server log keeps the detail. The
  classification is the one browser sign-in errors use (`connect_error`).
- Discovery follows the MCP authorization spec's well-known fallbacks (RFC
  9728 path-inserted then root protected-resource metadata; RFC 8414 and
  OpenID Connect locations for the authorization server). A 404 tries the
  next location, any other failure ends discovery, and a server with no
  protected-resource metadata is its own authorization server. Order and
  rationale: `discover_resource_metadata` and
  `discover_oauth_server_metadata` in
  `crates/server/src/api/user_connections/mcp_oauth.rs`. An unreachable
  sign-in service is logged at info (it is a recorded outcome); policy blocks
  and failed setup log at warn.
- The check runs where the API layer wires it (REST, MCP, `/v1/platform/commands`);
  other surfaces leave a new preset `not_checked`. Presets saved before checks
  existed read `not_checked` until a check or a successful sign-in.

Sources: `crates/server/src/domains/mcp_servers/connection_check.rs`,
`crates/server/src/api/user_connections/connection_check.rs`.

#### DELETE /v1/platform/mcp-servers/{server_id}

Delete an MCP server.

**Response:** `204 No Content` on success, `404 Not Found` if not exists

### Security Considerations

1. **API Key Encryption**: API keys are encrypted at rest using envelope encryption (see `knowledge/security/encryption.md`)
2. **API Key Not Exposed**: The `api_key_encrypted` field is never returned in API responses
3. **Unique Names**: Server names must be unique within an organization to prevent configuration conflicts. Uniqueness is scoped to live servers: archiving or deleting a server releases its name, while a disabled one keeps it because it can be re-enabled (EVE-964).
4. **SSRF Protection**: MCP server URLs are validated on create/update (static check) and re-validated with DNS resolution before each tool call and `tools/list` fetch (`validate_url_dns_pinned`). Private IPs, loopback, link-local, and cloud metadata endpoints are blocked; the DNS-pinned check also prevents DNS-rebinding attacks by verifying every resolved IP on each outbound request (TM-TOOL-018).

## MCP as Virtual Capabilities

MCP servers integrate into the capability system as "virtual capabilities". This allows agents to select MCP servers alongside built-in capabilities using the same UI.

### Capability ID Format

MCP capabilities use a prefixed ID format:
```
mcp:{server_uuid}
```

Example: `mcp:01933b5a-0000-7000-8000-000000000501`

When this capability is enabled on an agent, tools from this MCP server become available with prefixed names (e.g., `mcp_microsoft_learn__search`).

### Tool Name Prefixing

To avoid naming conflicts, MCP tools are prefixed with the server name using a **double underscore** separator:
```
mcp_{server_name}__{tool_name}
```

The double underscore (`__`) separator allows single underscores inside server names (e.g., `microsoft_learn`). A sanitized server prefix must be nonempty and contain neither consecutive nor trailing underscores. Configuration rejects ambiguous names; runtime paths also exclude existing invalid configurations so they cannot publish or invoke a different server/tool pair. The shared validation contract lives in `crates/contracts/src/runtime/mcp_server.rs`. Tool names may contain underscores, including consecutive ones.

**Examples:**
- Server `microsoft_learn` with tool `search` → `mcp_microsoft_learn__search`
- Server `github` with tool `search_repos` → `mcp_github__search_repos`
- Server `atlassian_jira` with tool `create_issue` → `mcp_atlassian_jira__create_issue`

**Parsing:** To extract server name and tool name:
1. Verify the name starts with `mcp_`
2. Find the double underscore separator `__`
3. Server name is between `mcp_` and `__`
4. Tool name is everything after `__`

### Tool Discovery

Tools are discovered from MCP servers via the `tools/list` JSON-RPC method:

**Request:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/list"
}
```

**Response:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "tools": [
      {
        "name": "search",
        "description": "Search for content",
        "inputSchema": { "type": "object", ... }
      }
    ]
  }
}
```

### Tool Caching

Organization MCP capabilities without an acting identity use the server row
(`cached_tools` + `tools_cached_at`) and its bounded stale-while-revalidate
behavior. OAuth catalog attachments use a separate cache keyed by their declared
acting identity:

| `actsAs` | Identity key | Storage |
|---|---|---|
| `none` | preset | organization server row |
| `service` | preset + agent | persistent service cache |
| `user` | preset + user | process memory only |

The server-provided `ttlMs` controls freshness for identity-scoped entries. A
missing, zero, or negative value disables caching. `cacheScope: public` removes
the credential hash from the key, but never removes the agent or user identity.
`cacheScope: private` keeps a SHA-256 credential hash in the key.

The connection grant is resolved before every cache lookup. A missing or revoked
grant cannot serve cached tools and invalidates that identity's entries. Entries
older than 24 hours are omitted from batch tool resolution. A refresh failure
may use a stale entry only inside that maximum age. Concurrent first fetches for
the same identity and authorization context are coalesced.

### Tool risk labels

A person can save a risk label on an organization server's tool: `read_only` or
`changes`. Tool approval reads tool hints, and an MCP tool defaults to
`open_world`, so without a label every MCP tool asks in the normal mode.

- The person's label always wins over the tool's own annotations (user decision
  2026-10-10). `read_only` also clears `open_world`, or it would still ask.
- Labels are keyed by server and tool name, so they survive tool refreshes.
- Suggestions (user decision 2026-10-10, "rating suggests"): on request a
  decision model rates each tool without a label, with the same question Tools
  in Shell ratings ask, and fills `suggested_label` only. It is shown, never
  applied: prompts change once a person confirms it by setting the label. A
  failed rating keeps the previous suggestion. Setting a label drops the
  suggestion; clearing keeps it.
- Who rates: an org with `system_decisions: organization` uses its own decision
  default, session-less like the Slack relevance check (personal providers fail
  closed, usage goes to the structured log). If that model cannot be resolved
  the request is a 503 and never falls back to the deployment
  (THREAT[TM-LLM-037]). Every other org uses the deployment's decisions
  service; none configured is a 503.
- The MCP catalog settings page has a Tools dialog per server: the tool list,
  the server's own hints in plain words, a Default / Read only / Changes things
  choice, "Use suggestion", and "Suggest labels".
- Every path that builds session tool definitions applies labels from one batch
  query: agent `mcp:{id}` capabilities on both worker paths, and catalog-preset
  attachments.
- Servers outside the catalog (user decision 2026-10-10, "do all 3"):
  - Inline servers carry `tool_labels` in their own config. On a catalog
    attachment they win over the preset's saved labels.
  - Session-scoped servers drop `tool_labels` before merging: the agent can
    write them itself mid-session, and a label only relaxes approval.
  - A person's custom server keeps labels in the same table, keyed by its own
    row; the turn's user layer loads them in one query. The owner lists the
    tools live with their own credential (custom servers keep no tool list)
    and sets labels through owner-scoped routes. A person's catalog entry uses
    the preset's labels.

Sources: [`tool_labels`](../../crates/server/src/domains/mcp_servers/tool_labels/mod.rs),
[`suggestions`](../../crates/server/src/domains/mcp_servers/tool_labels/suggestions.rs),
[Tools dialog](../../apps/ui/src/components/mcp/mcp-tool-labels-dialog.tsx),
[`McpToolLabel`](../../crates/contracts/src/runtime/mcp_server.rs),
[`McpCapability`](../../crates/core/src/mcp/capability.rs).

### Tool Execution

MCP tools are executed via the `tools/call` JSON-RPC method:

**Request:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/call",
  "params": {
    "name": "search",
    "arguments": { "query": "Azure functions" }
  }
}
```

**Response (Plain JSON):**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "content": [
      { "type": "text", "text": "Search results..." }
    ],
    "isError": false
  }
}
```

**Response (Server-Sent Events format):**

Some MCP servers (e.g., Microsoft Learn) return responses in SSE format:
```
event: message
data: {"jsonrpc":"2.0","id":1,"result":{"content":[...],"isError":false}}
```

The executor automatically detects and parses both formats:
- If response starts with `event:` or contains `\ndata:`, parse as SSE
- Extract JSON from the `data:` line
- Otherwise, parse as plain JSON

### MCP Content Types

MCP tool results can contain various content types:

| Type | Fields | Description |
|------|--------|-------------|
| `text` | `text` | Plain text content |
| `image` | `data`, `mime_type` | Base64-encoded image |
| `resource` | `uri`, `mime_type`, `text` | External resource reference |

The executor converts MCP content to the internal format:
- Single text content → simplified `{ "result": "text" }`
- Multiple text/resource blocks → `{ "content": [...] }`
- **Image content → extracted as `ToolResultImage`** and sent to the LLM as native image content blocks (not embedded in JSON). This enables the LLM to visually analyze images returned by MCP tools.
- Image-only responses → `{ "result": "[N image(s)]" }` with images as separate `ToolResult.images`
- Errors → `{ "error": "message" }`

### LLM Provider Compatibility

**Anthropic Provider:**
- Text content blocks must be non-empty (Anthropic API rejects empty strings)
- Assistant messages with tool calls but empty text are valid - the empty text is filtered out
- The conversion layer automatically filters empty text blocks before sending to the API

**OpenAI Provider:**
- Empty text content is allowed
- No special filtering required

### UI Integration

In the capability selector UI, MCP capabilities are displayed with:
- An "MCP" badge to distinguish them from built-in capabilities
- Server name as the capability name
- Server description as the capability description
- List of available tools

The catalog, the connections list, and a person's own MCP servers use the title and icon the remote server publishes as the heading and mark. The operator name stays the slug, and a plugin connection display name still wins over the discovered title. Discovery and the icon rules live in `crates/server/src/domains/mcp_servers/presentation.rs`.

### Tool-parameter credentials

Some MCP servers require a credential as a tool argument rather than an HTTP
authorization header. Those values use the [common resource ownership and
grant contract](../security/resource-access.md), independently of the Agent
blueprint. The binding limits the attached endpoint and parameter receiving it.
Values enter through secure write-only provisioning, remain encrypted at rest,
and are never returned by a management API.

Before reason, the bound parameter is removed from the model-visible tool
schema. After the original model tool call is persisted, the MCP executor
rejects an attempted override and injects the decrypted value into a cloned
outbound argument object. The model, events, narration, and worker logs retain
only the original credential-free call. A missing value returns the structured
`credential_required` result with the owner's secure credential setup URL.

Runtime authority comes from the verified invocation and actual responder;
ownership alone does not share a credential. Rotation and revocation apply to
future calls, and an endpoint mismatch fails closed as unconfigured.

An unattended user OAuth attachment retains its normal connection-required
result before any parameter bindings are fetched or decrypted. Only proved
unattended invocations can defer to that OAuth path; unknown invocations,
private-context denials, and storage failures remain strict errors. The shared
[descriptor adapter](../../crates/server/src/domains/agents/credentials.rs)
applies this rule to direct and gRPC workers.

## Seed Data

The following MCP server is seeded by default:

| Name | URL | Description |
|------|-----|-------------|
| `microsoft_learn` | `https://learn.microsoft.com/api/mcp` | Microsoft Learn documentation server |

A demo agent "Microsoft Learn Assistant" is also seeded, configured to use this MCP server.

## Implementation Details

### Crate Structure

| Crate | Responsibility |
|-------|----------------|
| `everruns-core` | Neutral MCP wire/scoped config types (`ScopedMcpServer`, `McpToolDefinition`) and transport-independent tool-name helpers (`mcp_tool_name`, `parse_mcp_tool_name`, `is_mcp_tool`) |
| `everruns-core` (`mcp` feature) | MCP client transports plus virtual-capability IDs and adapter (`McpCapability`) |
| `everruns-server` | Control-plane `McpServer` records, API routes, database operations; its `worker_runtime` module holds the runtime adapter and scoped server resolution injected into `everruns-core` (`mcp` feature) |

### Key Components

**McpToolExecutor** (`crates/core/src/mcp/executor.rs`):
- Executes MCP tools by calling remote HTTP endpoints
- Parses tool names to extract server prefix and original tool name
- Caches server info for efficiency
- Handles both plain JSON and SSE response formats

**CompositeToolExecutor** (`crates/core/src/mcp/executor.rs`):
- Routes tool calls to appropriate executor
- MCP tools (prefixed with `mcp_`) → McpToolExecutor
- Built-in tools → ToolRegistry

**Server presentation** (`crates/server/src/domains/mcp_servers/presentation.rs`):
- Reads the public server card and protected-resource `resource_name` when a server is created, when its URL changes, and when a list is stale
- Folds `serverInfo` from a later handshake over that record
- Drops icons that are not same-origin images or small raster data URIs (TM-TOOL-062)

**gRPC Protocol** (`crates/internal-protocol/proto/worker.proto`):
- `GetTurnContext` returns `mcp_tool_definitions` with prefixed tool names
- `GetMcpServerByPrefix` resolves server info by name prefix
- The attachment's OAuth grant is read or invalidated through the internal
  `worker_get_mcp_connection_token` / `worker_invalidate_mcp_connection`
  commands over `ExecuteCommand`, which re-resolve the attachment the same way
  and refuse a provider or `actsAs` that does not match it (TM-TOOL-041)

### Error Handling

| Error | Response |
|-------|----------|
| Invalid tool name format | `400 Bad Request` with error message |
| MCP server not found | `404 Not Found` |
| MCP server unreachable | `502 Bad Gateway` with timeout after 60s |
| MCP tool returns error | Success with `{ "error": "message" }` in result |
| JSON-RPC error | Error propagated with code and message |
