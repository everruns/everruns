---
type: Specification
title: "MCP (Model Context Protocol) Specification"
description: "MCP server endpoint, OAuth 2.1 authentication, protocol, security."
tags:
  - everruns
  - integrations
---
# MCP (Model Context Protocol) Specification

## Abstract

Everruns exposes an MCP server endpoint (`/mcp`) so external MCP clients, Claude Desktop, Cursor, VS Code, etc., can interact with Everruns agents and tools over the [Model Context Protocol](https://spec.modelcontextprotocol.io). Authentication uses MCP-specific authentication and organization resolution: local anonymous identity is accepted only in `AUTH_MODE=none`, while deployed clients use personal access tokens or OAuth 2.1-issued MCP access tokens with mandatory PKCE and an exact resource audience. Regular browser session tokens are not accepted.

The endpoint is always mounted and is not part of the deployment or organization feature-flag
catalog. `FEATURE_MCP_ENDPOINT` is not a supported configuration variable, and stale
`mcp_endpoint` organization rows have no effect. Access is gated per request by MCP-specific
authentication, exact OAuth resource/audience binding, organization resolution, command policy,
and rate limiting rather than by availability opt-in.

Routing is intentionally split:

- REST API lives under `/api/*`
- MCP OAuth lives at `/oauth/*` (authorize, token, register)
- MCP JSON-RPC lives at `/mcp`
- OAuth discovery metadata lives at `/.well-known/oauth-authorization-server`
- Protected-resource metadata lives at `/.well-known/oauth-protected-resource/mcp` (RFC 9728 §3.1 path-derived for the `/mcp` resource). The bare `/.well-known/oauth-protected-resource` repeats it, because `/mcp` is the origin's only protected resource and agent-readiness scanners and some clients probe the root path first
- An agent that only knows the origin starts at `/llms.txt` (also what `GET /` returns for `Accept: text/markdown`, and what the `Link` header on `/` points to), then `/auth.md` and the RFC 9727 `/.well-known/api-catalog`. All are generated from live config in [`agent_discovery`](../../crates/server/src/api/agent_discovery.rs); the reverse proxy routes them, see `docs/sre/runbooks/authentication.md`
- The MCP server card lives at `/.well-known/mcp/server-card.json`. Its `version` and `serverInfo.version` are the running server's package version, the same value `initialize` and `server/discover` report and the same value a release tags. There is no separately edited version string. See [`MCP_SERVER_VERSION`](../../crates/server/src/api/mcp_endpoint/mod.rs).

Everruns also acts as an **MCP client** (connecting to remote MCP servers). That side is covered in [`knowledge/integrations/mcp-servers.md`](mcp-servers.md), with the in-process runtime path (shared core MCP module, HTTP + optional stdio transport, pluggable auth) in [`knowledge/integrations/runtime-mcp.md`](runtime-mcp.md). The client speaks the legacy (`2025-03-26`), current (`2025-06-18`), and 2026 stateless RC (`2026-07-28`) eras, auto-negotiated per server, see [`knowledge/integrations/mcp-servers.md`](mcp-servers.md) ("Multi-era protocol support").

This document describes Everruns' own `/mcp` *server* endpoint, which negotiates `2026-07-28`, `2025-11-25`, `2025-06-18`, and `2025-03-26` (see `SUPPORTED_PROTOCOL_VERSIONS` in [`mcp_endpoint`](../../crates/server/src/api/mcp_endpoint/mod.rs)). On `2026-07-28` complete results carry `ttlMs`/`cacheScope` cache hints ([`caching.rs`](../../crates/server/src/api/mcp_endpoint/caching.rs)); `resources/read` is `private` because its payloads are org-scoped, while `tools/list`, `resources/list` and `resources/templates/list` are `public` because they are static per protocol version. A read-only personal access token lists only the read-only tools, so its `tools/list` is `private` ([Personal Access Token Scopes](../security/pat-scopes.md)).

## Protocol

JSON-RPC 2.0 over Streamable HTTP (`POST /mcp` with JSON-RPC body).

Everruns supports MCP protocol versions `2026-07-28`, `2025-06-18`, and `2025-03-26`.

- `initialize` negotiates `protocolVersion` from the request body. When the client omits a version, Everruns falls back to `2025-03-26`. An exactly-supported version is echoed back; an unrecognized version negotiates down to the newest supported version that is not newer than the request (a client ahead of Everruns receives `2026-07-28`).
- All non-`initialize` requests may send `MCP-Protocol-Version`. When omitted, Everruns falls back to `2025-03-26`.
- Requests that send an unsupported `MCP-Protocol-Version` header are rejected with HTTP `400 Bad Request` and a JSON-RPC error payload.

### Statelessness (MCP 2026-07-28)

The endpoint is stateless request/response per JSON-RPC call, no `Mcp-Session-Id`, no sticky sessions, no server-side per-connection state. This already satisfies the `2026-07-28` stateless model: any request can hit any instance, with PostgreSQL as the shared source of truth. Adopting `2026-07-28` was protocol conformance, not re-architecture. Concretely:

- **`initialize` is optional.** `2026-07-28` removed the `initialize`/`initialized` handshake (SEP-2575). Everruns still accepts `initialize` for older clients because it creates no server state either way, and never requires a prior `initialize` for any method.
- **Client info rides in `_meta`.** Per-request client identity is read from `params._meta["io.modelcontextprotocol/clientInfo"]` (`{name, version}`) and used for telemetry only; nothing is stored.
- **Routing headers.** `2026-07-28` Streamable HTTP adds optional `Mcp-Method` and `Mcp-Name` request headers so gateways/load-balancers/rate-limiters can route on the operation without parsing the body. They are optional and the body stays authoritative; when present they must be singular and agree with the body (`Mcp-Method` vs the JSON-RPC `method`, and `Mcp-Name` vs `params.name` on `tools/call`), otherwise the request is rejected `400 Bad Request`. See [`knowledge/operations/production-deployment.md`](../operations/production-deployment.md#mcp-endpoint-scaling) for the proxy contract.
- **The richer tool shape** (`title`, `outputSchema`, `structuredContent`, entity-card tools) introduced in `2025-06-18` applies to `2025-06-18` and every later version, including `2026-07-28`; only the `2025-03-26` fallback omits it.
- **Result metadata.** `2026-07-28` requires every complete result to carry `resultType: "complete"`, and the listing/reading operations to carry caching hints. See [Cacheable results](#cacheable-results-2026-07-28).

### Cacheable results (2026-07-28)

Result metadata follows method and protocol boundaries through the shared
[`cache helper`](../../crates/server/src/api/mcp_endpoint/caching.rs). The
[`resource-read wrapper`](../../crates/server/src/api/mcp_endpoint/resources.rs)
chooses scope for skill files versus organization data across all success paths.

| Method | `resultType` | `ttlMs` | `cacheScope` |
|--------|--------------|---------|--------------|
| `tools/list` | `complete` | 5 min | `public` (`private` for a read-only personal access token, whose list is shorter) |
| `resources/list` | `complete` | 5 min | `public` |
| `resources/templates/list` | `complete` | 5 min | `public` |
| Org-data `resources/read` | `complete` | 30 s | `private` |
| Public skill list/get/read/directory | `complete` | 5 min | `public` |
| `server/discover` | `complete` | 30 s | `private` (org-specific Events support) |
| `tools/call` | `complete` (or `task`) |, |, |

`public` is only correct where the payload is identical for every caller: list catalogs and embedded public skill files. `resources/read` of org-scoped data (agents, capabilities, harnesses, models) remains `private`, since a cache keyed on the URI alone would serve one org's data to another. Tool results are never cacheable and carry `resultType` only; under the Tasks extension a task-creating call returns `resultType: "task"` instead.

Hints are emitted only under the negotiated `2026-07-28` protocol. They would be ignored by 2025-era clients, but gating keeps each era's responses exactly what that era specifies.

The Tasks extension runs `agent_run` and `session_send_message` as tasks, one per turn, driven by `tasks/get`/`tasks/update`/`tasks/cancel`. See [Tasks extension (2026-07-28)](#tasks-extension-2026-07-28) below.

### Supported Methods

| Method | Description |
|--------|-------------|
| `initialize` | Initialize MCP session and negotiate capabilities |
| `ping` | Health check / keep-alive |
| `tools/list` | Discover available tools |
| `tools/call` | Execute a tool |
| `resources/list` | Discover Everruns resources (one page; `cursor` accepted) |
| `resources/templates/list` | Discover the agent and session URI templates |
| `resources/read` | Read a resource or a filled template URI; an unknown ordinary resource is `-32002` with `data.uri`, an unknown skill file is `-32602` |
| `skills/list`, `skills/get` | (2026 Skills extension) Discover or directly look up public product skills |
| `resources/directory/read` | (2026 Skills extension) List a public skill directory's direct children |
| `tasks/get` | (2026-07-28 Tasks extension) Poll a task for status and the turn's result |
| `tasks/update` | (2026-07-28 Tasks extension) Provide input to a task in `input_required` |
| `tasks/cancel` | (2026-07-28 Tasks extension) Request cancellation of a task |

`tasks/list` is intentionally not implemented, SEP-2663 removed it, and Everruns never exposed a server-side task list. The `tasks/*` methods are only routed under the negotiated `2026-07-28` protocol; a `2025-*` client that sends them gets `-32601 Method not found`, and a `2026-07-28` client that did not declare the extension gets `-32021`.

### Entity Cards

Under negotiated protocols `2025-06-18` and newer, `agent_get_card` opens a
standard MCP Apps view via tool metadata, with structured card data and a
one-line text fallback. The static template is available through
`resources/read`; no entity HTML is embedded in the tool result. See
[MCP Apps](../ui/mcp-apps.md) for the wire contract and
[entity cards](../ui/mcp-cards.md) for the card presentation.

### Tool Metadata

`tools/list` returns only standard MCP tool fields.

- Under negotiated protocol `2025-06-18`, tool definitions may include `title`, `description`, `inputSchema`, `outputSchema`, and `annotations`.
- Under negotiated protocol `2025-03-26`, Everruns emits the older compatibility shape and omits newer `2025-06-18` fields such as `title` and `outputSchema`.
- `outputSchema` is attached only to tools with stable JSON outputs.
- Under negotiated protocol `2025-06-18`, when a tool has an `outputSchema` and returns valid JSON text, `tools/call` also returns `structuredContent` alongside the textual content block.

### Content Types

| Type | Fields | Description |
|------|--------|-------------|
| `text` | `text` | Plain text |
| `image` | `data`, `mime_type` | Base64-encoded image |
| `resource` | `uri`, `mime_type`, `text` | External resource reference |

## Tasks extension (2026-07-28)

Everruns' `/mcp` server implements the MCP Tasks extension
(`io.modelcontextprotocol/tasks`, SEP-2663). `agent_run` and
`session_send_message` start an agent turn that can run for minutes; with Tasks
the client gets a task back instead of waiting on the HTTP request, and polls
`tasks/get` until the turn ends. The schema of record is
`@modelcontextprotocol/ext-tasks` `core/v2`.

The surface is gated: it exists only under the negotiated `2026-07-28`
protocol, and only for a client that declared the extension in the request's
`params._meta["io.modelcontextprotocol/clientCapabilities"].extensions`. The
server advertises it in `initialize` capabilities under the same key. A
`2026-07-28` client that did not declare it gets `-32021`
(MissingRequiredClientCapability) on `tasks/*` and plain tool results from
`tools/call`; `2025-*` clients see no change.

### A task is one turn

A task names the turn that answered one input message, not the session. A
session goes back to work on the next message, so a session-scoped task would
leave `completed`, and an old handle would show a newer turn's reply; the spec
makes terminal states final. The handle is therefore
`{org_public_id}.{session_id}.{message_id}`:

- the org is in the handle because `tools/call` can target another org through
  `organization_id`, and `tasks/*` carry nothing but the handle;
- every `tasks/*` request re-resolves membership for that org and re-runs the
  session read policy, so the handle grants nothing by itself;
- the ids are UUIDv7, which meets the spec's "cannot be guessed" bar. A handle
  that does not parse, or names a session or message the caller cannot see, is
  `-32602 Unknown taskId`.

Each new message is a new task, and a finished task keeps its own reply.

### Status from the event log

Status comes from turn events, not session status. The first terminal turn
event after the input message ends the turn that answered it (a message sent
mid-turn steers the running turn), the same rule the waited message API uses.

| Turn state | Task status |
|------------|-------------|
| `turn.completed` | `completed`, `result` is the turn's reply as a tool result |
| `turn.failed`, `turn.sealed` | `completed` with `isError: true`, `statusMessage` says why |
| `turn.cancelled` | `cancelled` |
| open, parked on an `ask_user` form | `input_required` with the form under `inputRequests` |
| open, otherwise | `working`, `statusMessage` describes progress |

`failed` is never reported: the spec reserves it for JSON-RPC errors, and a
failed turn is a tool error. A completed result carries the reply as text and
`structuredContent` with `session_id`, `message_id`, the reply, and the
session's schema-bound `structured_result` when the turn reported one (see
[session tasks](../runtime-resources/session-tasks.md)).

### Questions, cancel

A parked `ask_user` question set is offered as an `elicitation/create` form
under the input key `ask_user:{tool_call_id}`; the key names the parked call
because one turn can ask more than once and the spec forbids reusing an
answered key. `tasks/update` sends the standard elicitation response; the
shared question-resolution operation validates it against the emitted
questions before the turn resumes. A key that is no longer outstanding is
acknowledged and ignored. There is no free-text `tasks/update`: a follow-up
message is `session_send_message`, which is its own task.

Tasks opt-in alone does not claim the client renders forms. A session gets the
`ask_user` pause hint only when the client also declares elicitation; otherwise
questions resolve from declared defaults.

`tasks/cancel` cancels the session's running turn cooperatively and
acknowledges; on a finished task it is a plain acknowledgment. `tasks/list` is
not implemented (SEP-2663 removed it).

### Verification

Beyond the domain tests, `tests/domain/mcp_tasks_interop_test.rs` drives
`/mcp` with the official TypeScript client (`@modelcontextprotocol/client`
plus `@modelcontextprotocol/ext-tasks`, pinned in `scripts/mcp-tasks-interop/`),
which validates every task response against the published schema: task
creation, settlement, per-message immutability, an `input_required` round trip,
cancel, and the `Mcp-Name` header. CI's domain shard installs the client;
locally run `scripts/mcp-tasks-interop.sh`.

Implementation: `crates/server/src/api/mcp_endpoint/tasks.rs`.

## Public Skills extension

The endpoint distributes the one public product skill, [`everruns`](../../skills/everruns/SKILL.md),
through the official [Skills extension](https://modelcontextprotocol.io/extensions/skills/overview),
with every task guide under `references/`: [`cli.md`](../../skills/everruns/references/cli.md)
owns command usage and examples, [`mcp.md`](../../skills/everruns/references/mcp.md) connection
setup, MCP transport, and platform operation, and
[`agent-authoring.md`](../../skills/everruns/references/agent-authoring.md) agent definition
changes. CLI guidance distinguishes installed-client conveniences from the server command
catalog; MCP-only work needs no local CLI. The server's copy matches its version, which is
why clients should prefer it to an older local copy. Organization-owned Skills registry
records and contributor workflows have different audiences and owners.

Publication uses an explicit build-time allowlist: adding a repository skill does
not automatically expose it. Excluded skills must be absent from discovery,
direct lookup, file reads, and directory reads. This keeps endpoint guidance
focused on work the endpoint can perform.

The server embeds complete trees at build time so an entry's frontmatter,
manifest, and resource bytes describe the same deployment. It preserves authored
frontmatter rather than projecting the registry's metadata model. Exact URI
lookup into embedded files avoids host filesystem traversal and serves supporting
files on demand. Catalog completeness and byte integrity are covered by
[`endpoint round-trip tests`](../../crates/server/tests/domain/mcp_endpoint_test/skills.rs).

The extension is declared and its new methods dispatched only for the 2026
protocol. Older clients retain ordinary Resources reads. Public skill payloads
may be shared by caches; live organization catalogs remain private. Both pass
through the existing MCP authentication and org-resolution boundary. Host skill
activation and approval remain the host's responsibility.

Implementation: [`skills.rs`](../../crates/server/src/api/mcp_endpoint/skills.rs),
[`build.rs`](../../crates/server/build.rs), and
[`discovery.rs`](../../crates/server/src/api/mcp_endpoint/discovery.rs).

## URL mode elicitation (2026-07-28)

Some values must never reach an MCP client. A session secret and a third-party
connection are both credentials: taken as `tools/call` arguments they would cross
the client, the model's context, and the event log. URL mode elicitation is the
protocol's answer, and Everruns implements the server half of it for two tools:

| Tool | Takes | Elicits |
|------|-------|---------|
| `session_set_secret` | `session_id`, `name` (never a value) | A server-rendered form that posts the value straight back to Everruns |
| `connect` | `provider` | A page that verifies the visitor, then hands off to the user-connections OAuth flow |

Both are registered only under the negotiated `2026-07-28` protocol
(`crates/server/src/api/mcp_endpoint/tool_registry.rs`). Before it there is no
MRTR to carry an elicitation, and the only other way to serve the call would be
to ask the client for the credential, which is precisely what must not happen.

### Delivery

The elicitation rides in an MRTR `input_required` result, never as a
server-initiated `elicitation/create` request: `/mcp` is stateless with no
server→client stream, and `2026-07-28` requires MRTR regardless. SEP-1036's
`-32042` URLElicitationRequiredError belonged to `2025-11-25` only and this
version forbids emitting it.

The round trip, all of it driven by the request:

1. The tool answers `input_required` with the elicitation and a `requestState`.
2. The user opens the URL and completes the interaction on an Everruns page.
3. The client retries the call, echoing `requestState` and its `accept`.
4. The retry finds the secret stored (or the connection live) and returns a
   normal result. That is how the client learns it worked.

A `decline` or `cancel` comes back as an ordinary result with `stored`/
`connected` false, not an error: the model should tell the user nothing was
stored rather than retry. A client that did not declare `elicitation.url` in
`_meta` gets `MissingRequiredClientCapability` (`-32021`) with
`data.requiredCapabilities`, per the per-request capability rule.

### State without a table

The endpoint stores nothing between rounds. The intent — collect secret X for
session Y, on behalf of user Z — is HMAC-signed (the JWT signing secret) into one
token that travels as both the URL's `token` parameter and `requestState`, with
the authenticated principal, the org, a nonce, and a 15-minute expiry inside.
MRTR treats `requestState` as attacker-controlled input, so it is verified for
integrity, expiry, and principal on every use, and state minted for another
intent is ignored rather than trusted.

### The pages, and the phishing rule

`GET/POST /mcp/elicitations/secret` and `GET /mcp/elicitations/connect`
(`crates/server/src/api/mcp_elicitation.rs`) are browser surfaces, not MCP
surfaces: they authenticate through the ordinary `AuthUser` extractor (cookie
session), not the MCP token path.

The token authenticates nothing on its own. Every page additionally requires the
visitor's own session **and** refuses to act unless that session is the principal
the token was minted for. That check is the mitigation for the attack the
elicitation spec describes: an elicitation URL handed to a different user, who
completes the authorization and has the resulting tokens bound to the attacker's
identity. It is also why `connect` points at an Everruns page rather than
straight at the third party's authorize endpoint — there has to be somewhere to
make the check. Org membership is re-read from the database at submit time
rather than trusted from the token, since it can be revoked in between.

The pages carry no scripts and no external resources, are never cached or framed,
and send `Referrer-Policy: no-referrer` so the token cannot leak onward.

## Session status reply snapshot

The status tool's latest output means the most recent non-empty text said to the
session, independent of the caller's event cursor, event-type filter, or event
page size. Direct replies and successfully delivered explicit messages share
the conversation contract; private commentary and unsent tool arguments never
become output. A turn that says nothing leaves the previous reply available.

The event page and its cursor retain incremental polling semantics. Reply lookup
walks reply-bearing events newest first in bounded pages, so noisy tools and
long runs of commentary cannot hide an older visible reply. Authorization stays
on the org-scoped event read path. See the [MCP endpoint](../../crates/server/src/api/mcp_endpoint/mod.rs)
and its [status regressions](../../crates/server/tests/domain/mcp_endpoint_test/status.rs).

## Form mode elicitation (2026-07-28)

The other half of elicitation, and the other MRTR use. `ask_user` (see
[ask-user.md](../execution/ask-user.md)) parks a turn on a small batch of
structured decisions; form mode is how an MCP client is asked them, instead of
being handed prose the model would have to parse an answer back out of.

`agent_run` and `session_send_message` return as soon as the message is
accepted, so the poll is where the question surfaces: a client calling
`session_get_status` on a session parked on `ask_user` gets an `input_required`
result carrying one `elicitation/create` with `mode: "form"` and a
`requestedSchema`. It answers on the retry, echoing `requestState` and its
`inputResponses`, and that same poll then reports the resumed session.

Two things a person must do outside the poll are reported beside the status,
for every client and protocol era: `sign_in_needed` (an MCP server or
connection the latest turn could not use: server, who signs in, absolute
console link) with a `sign_in_hint`, and `secret_needed` (a waiting secret
question: name and purpose) with a `secret_hint` pointing at
`session_set_secret`. A client that cannot render elicitations can still show
the link instead of the agent's prose alone
(`crates/server/src/api/mcp_endpoint/session_status.rs`).

### The mapping

`requestedSchema` is a restricted profile: a flat object of primitives and
enums, no nesting and no arrays. The question set flattens into it.

| Question | Becomes |
|---|---|
| single-select | one `string` property keyed by question id, `enum` of the offered labels, `enumNames` beside it, `default` when one is declared |
| multi-select | one `boolean` property per option, keyed `{question_id}__{index}` |
| secret | nothing — see below |

Option descriptions ride the property `description` alongside the question text,
so a client renders the trade-offs the model wrote rather than bare labels.

Free text is not projected. The profile has no way to say "one of these, or
something else", so a form-mode client chooses among the declared options;
`allow_other` still holds for the browser card and the typed answer endpoint.

Multi-select as booleans is a decision, not an oversight. The profile has no
array; a comma-joined string would have to be re-split against labels that may
contain commas, and refusing form mode for multi-select would leave a client
that *can* be asked staring at a parked turn. Booleans stay inside the profile
and round-trip losslessly, at the cost of a wide form. The key is the option's
index rather than its label, so the round trip does not depend on a
model-authored label being a usable property name.

MCP's accept/decline/cancel maps onto the `ask_user` contract's outcomes without
translation: `answered`, `declined`, `cancelled`. `timed_out` stays the server's,
from the deadline sweep. `cancel` is the one outcome the typed answer endpoint
refuses from a caller and accepts here, because it carries no answers — a
dismissed form claims nothing on the person's behalf.

A secret question is never projected. An `ask_user` answer is a tool result, so a
credential typed into a form property would be plaintext in the event log and in
model context for the rest of the session (TM-AGENT-016). A secret question set
is left to URL mode's `session_set_secret` page and the browser card.

### Gating, and why it is not URL mode's

A client that never declared `elicitation` does **not** get
`MissingRequiredClientCapability`. An unanswerable question is not a failed
call: the session's `ask_user` pause hint is declared only for a client that can
be elicited, so an unhinted turn already resolved the question with the model's
declared defaults (EVE-1057) instead of parking. Failing the poll would turn a
working headless run into an error. URL mode differs deliberately — a credential
genuinely cannot be obtained any other way.

`agent_run` therefore declares the session-level `ask_user` hint only when the
call's `_meta` declared `elicitation` over the `2026-07-28` protocol. The hint is
a claim about this client, and it is decided when the session is created.

### Resolution

The answer goes through the one shared question-resolution operation
(`crates/server/src/api/question_answers.rs`), the same one the browser card and
the typed answer endpoint use. `/mcp` gets no second implementation of
validation, attribution or idempotency: every selected label is checked against
the options in the emitted `tool.call_requested` rather than against anything in
the request (TM-AGENT-015), and a second answer loses the claim rather than
corrupting the turn. An answer that does not match what was asked is refused as
an error result with the turn still parked, so the client can correct the form
rather than lose the question.

`requestState` is the same signed, principal-bound, 15-minute token URL mode
uses, over a question-set intent (session + tool call id) instead of a URL one.
State minted for another question set is stale rather than fatal: the poll
elicits afresh.

## Architecture

The Tier-2 `discover`, `query`, and `execute` tools share their catalog search,
Bashkit execution, positional rewriting, limits, and output/error formatting
with the built-in `platform` capability. The shared implementation is
`crates/server/src/worker_link/platform_command_surface.rs`; MCP authentication and
organization selection remain endpoint-adapter concerns. This prevents the
agent-facing platform catalog from drifting from `/mcp`.

### Crate Map

| Crate | Module | Responsibility |
|-------|--------|----------------|
| `everruns-server` | `auth/mcp_oauth/mod.rs` | OAuth 2.1 endpoints (register, authorize, token) |
| `everruns-server` | `api/mcp_servers.rs` | HTTP CRUD routes for MCP server management |
| `everruns-server` | `services/mcp_server.rs` | Business logic, tool caching, permission policies |
| `everruns-server` | `storage/repositories/mcp_servers/mod.rs` | PostgreSQL persistence |
| `everruns-core` | `mcp_server.rs` | Domain types (`McpServer`, `McpToolDefinition`, content types), tool name helpers |
| `everruns-core` (`mcp` feature) | `capability.rs` | Virtual capability wrapper, tool-to-definition conversion |
| `everruns-core` (`mcp` feature) | `http.rs` | HTTP tool execution, SSE parsing, image extraction |
| `everruns-internal-protocol` | `worker.proto` | gRPC for tool context and server resolution |

## OAuth 2.1 Authentication

External MCP clients authenticate via OAuth 2.1 with mandatory PKCE (S256). The module is **backend-agnostic**: it works identically with BuiltinAuthBackend (OSS) and external providers like PropelAuth (SaaS). It follows the same pattern as CLI auth: the authorize endpoint requires an authenticated user via the `AuthUser` extractor, delegating identity verification to whatever auth backend is configured.

### Design Decisions

1. **Backend-agnostic**: MCP OAuth sits alongside the auth backend, not inside it. No changes to `AuthBackend` trait.
2. **Same pattern as CLI auth**: The authorize endpoint requires `AuthUser`, works with any backend.
3. **OAuth 2.1 + PKCE**: Authorization code grant with mandatory PKCE (S256). No implicit grant.
4. **Dynamic client registration**: Per RFC 7591, MCP clients register themselves at runtime.
5. **MCP OAuth tokens are standard JWTs**: Signed with the same `AUTH_JWT_SECRET`, using the standard `token_type: "access"` claim (same as regular access tokens).
6. **Scoped to org**: Authorization grants are scoped to a specific organization.

### Flow

```
MCP Client → GET {issuer}/.well-known/oauth-authorization-server
           ← Server metadata (endpoints, PKCE support)

MCP Client → POST /oauth/register
           ← client_id, client_secret (dynamic registration)

MCP Client → GET /oauth/authorize?client_id=...&code_challenge=...&state=...&redirect_uri=...
           → Not authenticated → 302 redirect to frontend login with return_to
           → Authenticated → show authorization confirmation
           → User approves → issue authorization code
           ← Redirect to redirect_uri with ?code=...&state=...

MCP Client → POST /oauth/token (grant_type=authorization_code, code=..., code_verifier=...)
           ← { access_token, token_type, expires_in, refresh_token }

MCP Client → POST /mcp (with Authorization: Bearer <access_token>)
           ← MCP JSON-RPC responses
```

The consent page submits to the same-origin authorize endpoint. After approval,
the browser follows the registered callback and any redirects the client makes
from it. Browser CSP `form-action` applies to the entire form navigation chain,
including destinations the authorization server cannot know in advance. The
consent page therefore omits that directive while retaining the other CSP
directives and escaping client-supplied text; other pages keep the baseline
same-origin `form-action` rule. A browser check must follow a callback that
redirects to a second origin or loopback port, since an HTTP-only assertion of
the authorization response cannot detect a browser-blocked second hop.

### Endpoints

#### GET /.well-known/oauth-authorization-server

OAuth 2.0 Authorization Server Metadata (RFC 8414). No auth required.

The `issuer` is the backend root URL (e.g. `https://app.example.com`). OAuth endpoints live at the server root alongside `/mcp`.

**Response:**
```json
{
  "issuer": "https://app.example.com",
  "authorization_endpoint": "https://app.example.com/oauth/authorize",
  "token_endpoint": "https://app.example.com/oauth/token",
  "registration_endpoint": "https://app.example.com/oauth/register",
  "response_types_supported": ["code"],
  "grant_types_supported": ["authorization_code", "refresh_token"],
  "code_challenge_methods_supported": ["S256"],
  "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "private_key_jwt"],
  "scopes_supported": ["mcp"],
  "token_endpoint_auth_signing_alg_values_supported": ["ES256", "ES384", "RS256", "PS256", "EdDSA"],
  "client_id_metadata_document_supported": true,
  "authorization_response_iss_parameter_supported": true
}
```

`authorization_response_iss_parameter_supported` declares RFC 9207 support: every authorization response, success *and* error, carries an `iss` parameter naming the issuer, so a client talking to several authorization servers can detect a mix-up attack before it sends the code to a token endpoint. Advertising the capability obliges the server to always send it; a client that sees the flag and no `iss` must reject the response.

`registration_endpoint` stays advertised: DCR is deprecated as of `2026-07-28` in favor of Client ID Metadata Documents, but many MCP clients in the field still register and the deprecation window is at least 12 months. Both work; see [Client ID Metadata Documents](#client-id-metadata-documents-cimd).

#### Client ID Metadata Documents (CIMD)

A client may skip registration and send the HTTPS URL of its metadata document as `client_id` (Claude: `https://claude.ai/oauth/mcp-oauth-client-metadata`, ChatGPT: `https://chatgpt.com/oauth/client.json`). Code: `crates/server/src/auth/mcp_oauth/cimd.rs`; document checks shared with the client side: `ClientMetadataDocument::parse` in `crates/core/src/mcp/oauth/protocol/client_metadata.rs`.

- **Any HTTPS client URL is accepted**, as DCR accepts any registration. CIMD proves control of a URL, not trustworthiness, so the consent page shows the document's host ("Identified by its metadata document at claude.ai") next to the self-declared name, and Settings > AI clients shows it as "Verified by".
- **Fetch** (THREAT[TM-MCP-018]): the core SSRF-safe pinned client. HTTPS only, public addresses only (checked after DNS and pinned for the connection), no redirects, 5 kB cap, 5 s timeout.
- **Checks**: the document names itself byte for byte, lists redirect URIs (matched exactly, loopback ports per RFC 8252 as for DCR), declares `none` or `private_key_jwt` (shared secrets refused), and `private_key_jwt` has exactly one HTTPS `jwks_uri` or inline `jwks`. Non-HTTPS display links are dropped.
- **Cache**: the document becomes the client's `oauth_clients` row (`source = metadata_document`), re-fetched on authorization when older than one hour. Grants, codes and refresh tokens key on `client_id` exactly as for DCR clients. The token endpoint uses the row consent was given under and never re-fetches the document. A document can never take over a registered client: DCR ids are never URLs, and the upsert refuses a non-CIMD row.
- **Client authentication**: `none` relies on PKCE. `private_key_jwt` (ChatGPT) must send an RFC 7523 assertion signed by a key from the client's JWKS, `iss`/`sub` the `client_id`, `aud` the token endpoint or issuer, lifetime at most 5 minutes, `jti` single use (Valkey when configured, else per replica). A CIMD client sending `client_secret` is refused.
- **Logos and links**: `logo_uri`, `client_uri`, `tos_uri` and `policy_uri` from the document, or from a DCR registration (RFC 7591 fields, HTTPS only), are stored. The logo is fetched once per URL (128 kB, PNG/JPEG/GIF/WebP/ICO by magic bytes, or SVG declared as such) and served as a `data:` URL, so the consent page and the console never load third-party images and the client never learns who looked.

#### GET /.well-known/oauth-protected-resource/mcp

Protected Resource Metadata for MCP-aware OAuth clients. No auth required.

The path-specific URL is derived per [RFC 9728 §3.1](https://datatracker.ietf.org/doc/html/rfc9728#section-3.1) for the `/mcp` resource: `{root}/mcp` → `{root}/.well-known/oauth-protected-resource/mcp`. The root `/.well-known/oauth-protected-resource` URL is intentionally **not** served, it would be the PRM for a resource at `/`, which Everruns does not expose. Real MCP providers (e.g. Atlassian) only serve the path-specific URL, so OSS canonicalises on the same shape.

Everruns advertises `/mcp` as the protected resource and points clients at the same OAuth issuer and token endpoints used by the rest of the MCP flow.

### 401 WWW-Authenticate Header (RFC 9728)

Per [RFC 9728 §5.1](https://datatracker.ietf.org/doc/html/rfc9728#section-5.1) and the MCP 2025-06-18 auth spec, unauthenticated requests to `/mcp` return `401 Unauthorized` with a `WWW-Authenticate` header pointing at the protected-resource metadata document:

```
WWW-Authenticate: Bearer realm="mcp", resource_metadata="https://app.example.com/.well-known/oauth-protected-resource/mcp"
```

The `resource_metadata` URL is derived from the configured API base URL (stripping `/api` or `$API_PREFIX`) and uses the path-specific PRM URL for the `/mcp` resource. Implementation: `crates/server/src/api/mcp_endpoint/mod.rs` attaches a tower layer to the MCP router that injects the header on 401 responses and leaves other status codes untouched.

#### POST /oauth/register

Dynamic Client Registration (RFC 7591). No auth required.

**Request:**
```json
{
  "client_name": "Claude Desktop",
  "redirect_uris": ["http://localhost:12345/callback"],
  "application_type": "native"
}
```

`application_type` (OIDC, optional) is accepted as `native` or `web`; anything else is rejected. A client that declares `web` may not register an `http://` loopback callback, it has no local process to receive one. Unlike OIDC, an **omitted** `application_type` is treated as unstated rather than defaulting to `web`: every MCP client in the field today omits it and registers a loopback URI, so defaulting would reject all of them.

**Response:** `201 Created`
```json
{
  "client_id": "mcp_client_...",
  "client_secret": "mcp_secret_...",
  "client_name": "Claude Desktop",
  "redirect_uris": ["http://localhost:12345/callback"]
}
```

**Redirect URI policy.** Each `redirect_uris[*]` must parse as an absolute URL with no fragment and use one of the allowed schemes:

- `https://` to any host.
- `http://` only when the host is loopback: `localhost`, an IPv4 in `127.0.0.0/8`, or `[::1]`.

All other schemes, including `javascript:`, `data:`, `file:`, `vbscript:`, custom app schemes, protocol-relative `//host/...`, and unparseable/relative URIs, are rejected with `400 invalid_redirect_uri`. The same check is enforced again at `GET /oauth/authorize` and `POST /oauth/authorize` confirmation as defense in depth, so a previously registered unsafe URI cannot become an open-redirect target. See `crates/server/src/auth/mcp_oauth/mod.rs::validate_redirect_uri` for the canonical policy.

#### GET /oauth/authorize

Authorization endpoint. Redirects to login when no session cookie is present.

**Query Parameters:**
- `client_id` (required)
- `redirect_uri` (required, must match registered URI)
- `response_type=code` (required)
- `code_challenge` (required, S256)
- `code_challenge_method=S256` (required)
- `state` (required)
- `scope=mcp` (optional, defaults to `mcp`)

**Flow:**
1. Check for valid session cookie
2. Not authenticated → 302 redirect to `{FRONTEND_URL}/login?return_to=/oauth/authorize?...`
3. User logs in → browser navigates back to `/oauth/authorize?...` (now with cookie)
4. Authenticated → validate client_id and redirect_uri, then render a confirmation page
5. User approves → generate authorization code
6. Redirect to `redirect_uri?code=...&state=...`

The confirmation page is rendered by the backend because `/oauth/*` routes are
root-level OAuth endpoints, not frontend application routes. It shows the
registered client name and client ID, signed-in user, redirect URI, requested
scope, and the concrete MCP access being granted. It deliberately shows no
organization: MCP OAuth tokens are user-scoped (the access token carries no
`org_id`) and resolve org per request, so naming a single org on the consent
page would misrepresent the grant. Canceling redirects back to the registered
redirect URI with `error=access_denied` and the original `state`.

Authorization codes: random 32-byte hex, 5-minute TTL, one-time use, stored with PKCE challenge.

#### POST /oauth/token

Token exchange. No cookie/session auth, uses client credentials.

**Request (authorization_code grant):**
```
grant_type=authorization_code
code=<authorization_code>
client_id=<client_id>
client_secret=<client_secret>
redirect_uri=<redirect_uri>
code_verifier=<pkce_verifier>
```

**Request (refresh_token grant):**
```
grant_type=refresh_token
refresh_token=<refresh_token>
client_id=<client_id>
client_secret=<client_secret>
```

**Response:**
```json
{
  "access_token": "<jwt>",
  "token_type": "Bearer",
  "expires_in": 900,
  "refresh_token": "<opaque>"
}
```

`expires_in` mirrors the actual JWT lifetime (`AUTH_JWT_ACCESS_TOKEN_LIFETIME`,
default 900 seconds). It is not a separate MCP-specific constant.

### Access Tokens

MCP OAuth access tokens are JWTs signed with `AUTH_JWT_SECRET`, but minted distinctly from browser/session/API tokens via `JwtService::generate_mcp_access_token()`. They are **resource-bound** (RFC 8707): `token_type="mcp_access"` and `aud` is the canonical `/mcp` resource URL.

```json
{
  "sub": "<user_id>",
  "email": "<email>",
  "name": "<name>",
  "roles": ["user"],
  "token_type": "mcp_access",
  "aud": "https://app.example.com/mcp",
  "exp": 1711234567,
  "iat": 1711230967
}
```

Audience binding (TM-MCP-006 / EVE-596) keeps the `/mcp` and `/api/*` surfaces isolated, preventing an OAuth confused-deputy:

- The general `/api/*` path (`AuthUser` → `AuthBackend::validate_token` → `JwtService::validate_access_token`) **rejects** `mcp_access` tokens, a token authorized only for `/mcp` cannot act as a full user token on the REST API.
- The `/mcp` endpoint uses a separate `McpAuthUser`/`McpResolvedOrg` extractor (`AuthBackend::validate_mcp_token` → `JwtService::validate_mcp_access_token`) that **accepts only** `mcp_access` tokens bound to the exact `/mcp` resource, and rejects regular session/access tokens and cookie sessions. Personal access tokens (`evr_pat_`) remain accepted on `/mcp` as intentional programmatic credentials.

Acting-as-user is preserved (claims still carry the user's identity and roles); only the unbounded-resource scope is removed. The access-token lifetime is the configured JWT access-token lifetime; MCP refresh tokens are opaque, stored hashed, and rotated by the OAuth flow (rotation re-mints an `mcp_access` token with the same audience).

### Database Schema

The OAuth tables, `oauth_clients`, `oauth_authorization_codes`, `oauth_refresh_tokens`, are defined
in [`crates/server/migrations/legacy/009_v0.8.8.sql`](../../crates/server/migrations/legacy/009_v0.8.8.sql).

The shapes that carry security intent: secrets and codes are stored **hashed**, never in plaintext;
authorization codes are single-use (`consumed`) and carry the PKCE challenge and method; and both
codes and refresh tokens expire. Authorization codes and refresh tokens cascade on user deletion, so
revoking a user revokes their grants.

### Route Mounting

MCP OAuth routes are mounted in `BuiltinAuthBackend::auth_routes()` alongside CLI auth routes:

```rust
fn auth_routes(&self) -> Option<Router> {
    let auth_routes = routes::routes(self.clone());
    let cli_routes = cli_auth_routes(cli_state);
    let mcp_oauth_routes = mcp_oauth::mcp_oauth_routes(mcp_oauth_state);
    Some(auth_routes.merge(cli_routes).merge(mcp_oauth_routes))
}
```

The well-known endpoint is also merged, the API prefix is handled by constructing the full URL in the metadata response.

### External Auth Backend (PropelAuth)

Works automatically because:
1. `POST /oauth/register`, no auth needed, backend not involved
2. `GET /oauth/authorize`, resolves user from cookie, redirects to login if needed
3. `POST /oauth/token`, validates code + PKCE, mints a resource-bound `mcp_access` JWT via `JwtService::generate_mcp_access_token()`. Backend not involved.
4. Token validation, the `/mcp` endpoint calls `AuthBackend::validate_mcp_token(token, resource)`, NOT the general `validate_token()`. External backends that issue their own MCP tokens must override `validate_mcp_token` to enforce the same audience binding (the OSS default fails closed); the mint + validate split is exposed on `JwtService`/`AuthBackend` for this purpose (TM-MCP-006).

External backends only need to ensure their login page honors the shared `return_to` query parameter (see [Login Page Contract](../security/authentication.md#login-page-contract) in the authentication spec). `return_to` is the single public auth-resume parameter across app, MCP OAuth, and CLI flows, there is no separate `redirect_to`.

## Security

| Threat | Mitigation |
|--------|------------|
| OAuth code interception | PKCE mandatory (S256). Codes hashed (SHA-256), 5-min TTL, one-time use. |
| Client secret leak | Stored hashed. Shown only at registration. |
| Open redirect | Redirect URIs must exactly match pre-registered values. |
| CSRF | State parameter required and validated by client. |
| Refresh token theft | Stored hashed, 30-day TTL, rotation on use. |
| MCP token confused-deputy | Access tokens are resource-bound (`token_type="mcp_access"`, `aud={root}/mcp`). `/api/*` rejects them and `/mcp` rejects regular session/access tokens (TM-MCP-006). |
| Unauthorized MCP access | Permission policies: `MCP_SERVER_VIEW`, `MCP_SERVER_MANAGE`, `MCP_SERVER_DANGEROUS`. |
| SSRF via MCP server URL | URLs validated on create/update and re-validated at execution time. Private IPs, loopback, link-local, and cloud metadata endpoints blocked. |
| API key exposure | Encrypted at rest (envelope encryption). Never returned in API responses. |
| Tool name collision | Double-underscore prefix scheme ensures unambiguous tool routing. |

See `knowledge/security/threat-model.md` for the full threat model.

## Multi-Organization Support

MCP clients authenticate via OAuth 2.1 Bearer tokens, which don't carry org context (unlike browser sessions that use the `everruns_org` cookie). Two mechanisms enable multi-org access:

### Tier 0 Tools

| Tool | Description |
|------|-------------|
| `me` | Returns current user profile and default organization context |
| `list_organizations` | Lists all orgs the user belongs to, with roles |

### Per-Call `organization_id` Override

All org-scoped tools (`agent_run`, `session_send_message`, `session_get_status`, `agent_get_card`, `discover`, `query`, `execute`, and the room tools in [Rooms](../runtime-resources/rooms.md#mcp)) accept an optional `organization_id` parameter (format: `org_{32-hex}`). The `2026-07-28` Tasks methods (`tasks/get`, `tasks/update`, `tasks/cancel`) accept it as a request param too, resolved through the same path. When provided:

1. User membership is validated against the database (not stale JWT claims)
2. A `ResolvedOrg` is constructed for the target org
3. The tool executes in that org's context

When omitted, the default org is used (first org from the user's membership list).

### Design Decisions

1. **Stateless per-call override**: no session state needed. Each tool call independently targets an org.
2. **DB-validated membership**: JWT org claims may be stale; always check DB for fresh membership.
3. **`discover` accepts `organization_id` for consistency**: catalog search itself is effectively org-agnostic today, but the argument keeps org-scoped routing uniform across tools and leaves room for future org-specific catalog visibility.
4. **No `switch_organization` tool**: the MCP transport is stateless, so there is no server-side "current org" to switch. Tool descriptions tell clients to call `list_organizations` and pass `organization_id` directly on org-scoped calls.

## Error contract

This is the wire form of the general
[tool error contract](../execution/tool-execution.md#tool-error-contract): a
refusal is `permission_denied` with its reason, an actionable error carries a
`hint` with the next step, and only a fault is `internal`.

`tools/call` failures use the MCP-standard error shape
(`isError: true` plus a `content[0].text` string) **and** carry a
typed `structuredContent` envelope so LLM toolcallers can branch on a
machine-readable code instead of regexing prose.

```json
{
  "result": {
    "content": [
      { "type": "text", "text": "Tool timed out after 30000ms" }
    ],
    "isError": true,
    "structuredContent": {
      "code": "tool_timeout",
      "category": "transient",
      "retryable": true,
      "message": "Tool timed out after 30000ms"
    }
  }
}
```

`retry_after_seconds`, `hint`, and `cause_chain` are all optional and
omitted from the wire shape when the server doesn't have a concrete
value to set. Today they are populated only on the cases the server
can reason about, for example, `tool_not_found` ships a fixed `hint`
pointing the caller at `tools/list`. As more tool implementations
construct `McpExecuteError` directly (instead of going through the
prose-string decisions), more occurrences will populate the
optional fields with case-specific values.

The legacy `content[0].text` channel is preserved verbatim for MCP
clients that predate the envelope, `structuredContent` is additive,
not a replacement.

### `McpErrorCode` (closed vocabulary)

The full enum, per-variant default `category`/`retryable`, and
human-readable meanings live in
[`crates/contracts/src/runtime/mcp_server.rs`](../../crates/contracts/src/runtime/mcp_server.rs)
(`pub enum McpErrorCode` near line 477). The defaults there are
authoritative; this spec captures the contract around them.

`category` and `retryable` are defaults, not invariants, every
occurrence may override them when the server has stronger
information. For example, an `internal` failure whose root cause is
known to be transient still ships `retryable: true`.

### Closed vocabulary rules

* Adding a new code is a spec change. Add the variant to
  `McpErrorCode` in `crates/contracts/src/runtime/mcp_server.rs` and update this
  spec's narrative if the new code changes the contract (new
  category, new retry semantics, new client guidance).
* SDKs deserialise any unrecognised code into `unknown` (serde
  `#[serde(other)]`); they must not crash on a value they don't know.
* The decisions `classify_mcp_execute_error` in the same module
  recovers a structured envelope from the legacy `Result<String,
  String>` error path. New tool implementations should construct
  `McpExecuteError` directly when they have a precise code; the
  decisions exists for forward-compat with the existing prose-string
  failures.

## Not yet adopted from 2026-07-28

Deliberate gaps, recorded so the next pass does not have to re-derive them:

- **MRTR beyond elicitation.** `/mcp` answers `tools/call` with `resultType: "input_required"` only to carry an elicitation — [URL mode](#url-mode-elicitation-2026-07-28) for a credential, [form mode](#form-mode-elicitation-2026-07-28) for an `ask_user` question set; long-running work is expressed through the Tasks extension instead, and `prompts/get`/`resources/read` never elicit. (The *client* side is in [mcp-servers.md](mcp-servers.md). Everruns answering a form-mode elicitation *from* an attached server is the inverse direction and is not implemented.)
- **`subscriptions/listen`.** The consolidated notification stream. Task progress is polled through `tasks/get`, so nothing currently needs server push.
- **Roots, Sampling, Logging.** Deprecated in `2026-07-28` with a 12-month window. Everruns implements none of them, so there is nothing to remove.

## Implementation

See `crates/server/src/auth/mcp_oauth/mod.rs` for the OAuth implementation.
See `crates/server/src/api/mcp_endpoint/caching.rs` for the cacheable-result decoration.
See `crates/server/src/api/mcp_endpoint/mod.rs` for the MCP endpoint and multi-org tool handlers.
See `crates/server/src/api/mcp_endpoint/elicitation.rs` for the signed intent
token, the capability probe, and URL mode end to end;
`crates/server/src/api/mcp_endpoint/form_elicitation.rs` for form mode end to
end — the `ask_user` `requestedSchema`, the answer mapping, and the handler the
`session_get_status` poll calls; and `crates/server/src/api/mcp_elicitation.rs`
for the pages that complete a URL mode one. Each mode owns one file so the
endpoint's dispatcher stays a dispatcher.
See `crates/contracts/src/runtime/mcp_server.rs` for the `McpExecuteError` /
`McpErrorCode` / `McpErrorCategory` types backing the structured
error envelope.
