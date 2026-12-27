---
type: Specification
title: "Runtime MCP Client Specification"
description: "MCP client in the in-process runtime: shared core MCP module, transport abstraction (HTTP + optional stdio), pluggable auth."
tags:
  - everruns
  - integrations
---
# Runtime MCP Client Specification

> Part of the [MCP spec family](mcp.md). This document is the **decision record**
> for bringing the MCP (Model Context Protocol) **client** to the in-process
> [runtime](../foundations/runtime.md). It covers the shared client crate, transport
> abstraction (HTTP + optional stdio), pluggable authentication, and how the
> example coding CLI consumes MCP. Server/control-plane MCP-client behavior
> (org-managed servers, CRUD, gRPC) stays in [mcp-servers.md](mcp-servers.md);
> this spec extends that contract to embedded execution without duplicating it.

## Abstract

> **Status: implemented.** Core’s `mcp` feature exposes the shared client; the runtime
> builds `mcp_tool_definitions` from its scoped servers
> (`crates/core/src/host/mcp.rs`, `crates/core/src/host/runtime/mod.rs`). The paragraph
> below records the original problem state that motivated the extraction.

The MCP client already works on the control plane: org-managed and scoped
`mcpServers` are discovered and executed by the server (then `everruns-worker` /
`everruns-server`). Originally the **in-process runtime could not reach any of
it**: the dependency direction is `core ← runtime ← worker ← server`, the live
MCP client (`call_mcp_tool`, `fetch_mcp_tools`, auth resolution) lived in
`worker`/`server`, and the runtime hardcoded `mcp_tool_definitions: vec![]`. The
example coding CLI embeds the runtime with no server, so it originally had no
MCP at all, even though the runtime builders already accepted
`.mcp_servers(ScopedMcpServers)` and plumbed it into `Harness`/`Agent`/`Session`.

This spec records the decision to **extract the transport-agnostic MCP client
into a new `everruns-mcp` crate** that `runtime`, `worker`, and `server` all
depend on, wire it into the runtime's discovery + execution path, add an
**optional stdio transport behind a cargo feature** (hard-off in hosted
builds), and make **credential acquisition pluggable** so non-web (CLI) hosts
can authenticate. Acceptance is MCP working in the example coding CLI.

## HTTP response bounds

Every response from an MCP server is untrusted, including initialization,
continuations, task polls, resources, and error bodies. The [HTTP reader](../../crates/core/src/mcp/http/body.rs)
counts streamed bytes before retaining them and drops oversized bodies. A single
request deadline covers response headers and body reading; HTTP failures retain
their status and a bounded excerpt even if the body fails or stalls. This keeps
credential refresh and cache invalidation independent of error-body quality.

Operators can raise the ordinary response bound for legitimate large results;
see [MCP HTTP response limits](../../docs/sre/environment-variables.md#mcp-http-response-limits).
Discovery keeps its existing aggregate catalog budgets. DNS pinning, egress
policy, sessions, and multi-round-trip negotiation use the same request path.

## Motivation and constraints

The end goals for this work, and how the design meets each:

1. **Usable from the runtime.** Runtime embedders get MCP by configuring
   scoped `mcpServers`, no server, gRPC, or database required.
2. **Non-HTTP transport, hard-off in hosted capabilities.** stdio is supported
   for local runtime/CLI hosts but compiled out of the hosted product so it
   cannot exist there (multi-tenant process-spawn is out of scope for the
   hosted threat model).
3. **Reuse, not reinvention.** MCP remains a [virtual capability](../execution/capabilities.md);
   scoped-server merge, tool-name prefixing, SSRF validation, and content
   conversion are reused as-is.
4. **Session-style configuration.** The existing harness→agent→session
   `mcpServers` overlay (see [mcp-servers.md](mcp-servers.md)) is the only
   configuration surface; the runtime consumes it instead of ignoring it.
5. **Pluggable authentication.** The current OAuth flow is browser/redirect
   based. Runtime hosts are often CLI. Credential acquisition is an injectable
   trait so a CLI host can supply a static token / device-code flow while the
   server keeps its web OAuth.
6. **No duplication.** The worker/server stop carrying their own copy of the
   JSON-RPC client; they call `everruns-core` (`mcp` feature).
7. **Selectable MCP implementation.** The extracted client now lives behind
   core’s `mcp` feature; `mcp-stdio` is a separate process-execution opt-in.
8. **Acceptance: coding CLI.** `examples/coding-cli` exposes MCP via config and
   a `/mcp` affordance; an integration test drives a tool call end to end.
9. **Integration tests.** The crate ships transport-level integration tests
   against a mock MCP server; the runtime and coding CLI ship end-to-end tests.

## Decisions

### D1, Shared MCP module

[`crates/core/src/mcp`](../../crates/core/src/mcp/mod.rs), behind the `mcp`
feature, owns the transport-agnostic client and virtual-capability adapter. It
uses the portable kernel’s wire, egress, tool, and invoker contracts. Callers
inject an `EgressService`; core’s separate `direct-egress` feature supplies a
concrete HTTP transport. Facade batteries select and wire these features for
embedded applications. Host, worker, and server use one client implementation.

The extraction removed these duplicate implementations from worker/server:

| Former duplicate | Shared owner |
|-------|----------|
| `worker/src/mcp_executor.rs::call_mcp_tool`, `extract_json_from_response`, MCP-content → `ToolResult` conversion | `everruns-core` (`mcp` feature) transport + result mapping |
| `worker/src/mcp_executor.rs::{McpToolExecutor, CompositeToolExecutor}` | `everruns-core` (`mcp` feature) executors (server resolution stays injectable) |
| `server/.../mcp_servers/service.rs::fetch_mcp_tools` (tools/list) | `everruns-core` (`mcp` feature) discovery |

The wire types (`McpToolCallRequest`, `McpToolsListRequest`, `McpContent`, the
`McpError*` family, transport-independent tool-name helpers) **stay in `everruns-core`**: they are
already shared by API/OpenAPI and moving them would churn many call sites for
no benefit (goal 6).

### D2, Transport abstraction; stdio behind a cargo feature

Introduce a `McpTransport` trait in `everruns-core` (`mcp` feature) with two methods
(`list_tools`, `call_tool`) that take a logical request and return parsed
JSON-RPC results. Two implementations:

- **`HttpTransport`** (compiled with `mcp`): wraps the existing
  `EgressService` path, DNS-pinned SSRF validation
  (`validate_url_dns_pinned`), pinned-addr egress request, SSE-or-JSON
  response parsing. This is a straight lift of today's worker/server code, so
  hosted behavior is byte-for-byte unchanged.
- **`StdioTransport`** (behind `#[cfg(feature = "mcp-stdio")]`): spawns a local
  process and speaks newline-delimited JSON-RPC over stdin/stdout per the MCP
  stdio transport.

**Hard-off mechanism.** Core’s `mcp-stdio` feature is **not**
enabled by `server` or `worker`. The transport selector returns a typed
"transport not supported in this build" error for any non-HTTP `ScopedMcpServer`
when the feature is absent, and `McpServerTransportType` gains a `Stdio` variant
that the server's scoped-config validation rejects (mirroring the existing
`validate_scoped_mcp_servers` checks). The runtime and `examples/coding-cli`
enable the feature. This gives a compile-time guarantee that stdio code does
not exist in the hosted product, with a graceful runtime error as a
belt-and-suspenders secondary check. See [threat-model.md](../security/threat-model.md)
(new TM entry for runtime stdio MCP).

`ScopedMcpServer` gains the fields needed to describe a stdio server
(`command`, `args`, `env`), serialized to match the `.mcp.json`
local-server shape. These are ignored by HTTP transport and rejected by hosted
validation.

### D3, Pluggable authentication (`McpAuthProvider`)

Credential acquisition becomes a trait in `everruns-core` (`mcp` feature):

```text
trait McpAuthProvider {
    // Resolve an Authorization value (or other headers) for a given
    // logical server + auth mode, acquiring/refreshing as needed.
    async fn authorization(&self, server: &McpAuthRequest) -> Result<Option<McpCredential>>;
}
```

- The **server** implements the trait over the existing session-secret +
  `UserConnectionResolver` web-OAuth resolution. Its resolver owns token
  lifetime: it lazily refreshes near-expiry grants, coalesces concurrent
  refreshes, and atomically persists refresh-token rotation before returning
  the new access token.
- The **runtime/coding-CLI** provides simpler implementations: a static
  bearer/header provider, an env-var provider, and `OAuthAuthProvider`.

The OAuth half is shared inside the MCP module, including the Server browser
connection and token-refresh adapters. Hosts retain callback routing, scope and
registration-authentication policy, encrypted persistence and refresh locks.
[Cross-host contracts](../../crates/server/src/api/user_connections/tests/shared_oauth_contract.rs)
exercise discovery through stored grants; [replica contracts](../../crates/server/src/storage/connection_resolver/tests/shared_protocol.rs)
exercise the real shared exchange inside the Server lock. `everruns_core::mcp::oauth::protocol`
(extracted in EVE-879, now selected by core’s `mcp` feature) owns the
protocol steps, RFC 9728 protected-resource discovery, RFC 8414/OpenID
authorization-server metadata, RFC 7591 dynamic registration, PKCE, code
exchange, refresh, and RFC 9207 issuer validation, with no browser, no
listener, and no storage. Discovery preserves the protected-resource root fallback
and issuer-path OpenID/legacy fallbacks, stops on non-404 failures, and rejects
mismatched issuer metadata. Arbitrary provider error text and egress URLs never
enter protocol error diagnostics; only fixed error classifications survive. `everruns_core::mcp::oauth` binds them to MCP: discovery
starts at the *server* (its metadata names the issuer; absent that, its origin
is the issuer), the token is bound to the server with a `resource` indicator
(RFC 8707), and `prepare_login`/`complete_login` split the flow so the host
supplies only the callback leg, a loopback listener for a CLI, a redirect
route for the control plane. Persistence is the `McpTokenStore` trait.

The validated resource is part of the stored grant, not a value rediscovered at
refresh time. Code exchange, encrypted or file persistence, refresh-token rotation,
and process restart retain its exact spelling. Metadata absence at initial login
uses the configured MCP URL after the same validation. Legacy records without a
resource remain readable and their existing access token can run until refresh is
needed; refresh then requires a new login, without contacting the token endpoint.
The web host also binds the authorization round trip and refresh grant to the
server URL and OAuth configuration. Changed settings require reconnecting, rather
than sending an old grant to a new endpoint or assigning it another audience.

Outbound login can negotiate Client ID Metadata Documents (CIMD) through
`prepare_login_with_options`. A host-supplied configured or saved registration
wins; otherwise an explicitly advertised CIMD capability selects the host's
published HTTPS metadata URL as a public client, falling back to DCR when that
option is unavailable. Hosts retain ownership of issuer-scoped registrations
and must publish a document covering their redirect URIs. The client validates
the identifier's syntax and preserves its exact spelling, but never fetches
it. Authorization and token errors do not trigger a second registration attempt.
PKCE, callback state/issuer checks, resource binding and token persistence use
the same path for all client types. Build the published document with
`ClientMetadataDocument::public_client`; the `everruns` facade exposes
`OAuthLogin::begin_with_metadata_document`.

The server (connecting a person's or agent's MCP server from the console)
publishes its own document at `{BASE_URL}/v1/oauth/client-metadata.json`:
client name "Everruns", the instance icon and home page, a public client
(`none`), and one redirect URI, `{BASE_URL}/v1/connection-callbacks/mcp`.
A document lists redirect URIs exactly, so CIMD sign-ins share that callback,
which finds the server being connected from the pending-state cookie whose
`state` matches. Per-server callbacks stay for DCR and configured clients.
Order: a configured or previously registered client, then CIMD when the
issuer advertises it, then DCR. The document exists only when `BASE_URL` is a
public HTTPS address; local development (HTTP, loopback, private hosts) keeps
DCR because no authorization server could fetch it. Code:
`crates/server/src/api/user_connections/runtime_accounts.rs`
(`mcp_client_metadata_document`) and `mcp_oauth.rs`.

Every OAuth request goes through `EgressService` with DNS pinning. The
authorization-server URL is discovered *from the remote MCP server*, so it is
attacker-influenced input and must not bypass the egress boundary.
- `auth_mode = OAuth` no longer implies "web". "Lifetime"/refresh is owned by
  the provider implementation (e.g. a CLI provider may cache a token and
  refresh on 401), keeping the core executor stateless.

The existing untrusted-OAuth stripping for explicit scoped servers
(`scoped_mcp.rs::strip_untrusted_oauth_from_scoped_mcp_servers`) is preserved
and lives alongside the trait, explicit user config still cannot mint
connection tokens; only capability-contributed servers and the host-injected
auth provider can.

#### Outbound workload authorization (experimental)

The optional [WAG provider](../../crates/core/src/mcp/oauth/protocol/wag.rs)
implements the [MCP workload federation profile](https://github.com/modelcontextprotocol/ext-auth/blob/main/specification/experimental/workload-identity-federation.mdx)
for trusted embedded hosts. Enable `mcp-wag` and dedicate a client to the
verified agent's service connection. The host supplies a live policy, scoped
egress without redirects, a registered issuer and an approved target. Portable
declarations cannot request signing. The [control plane](../execution/injected-capabilities.md) can enable it for operator-approved sessions.

Discovery and invocation each recheck the binding, verify both sets of metadata
against the approved destination, and exchange a fresh assertion. The protected
resource must equal the HTTP endpoint. The provider refuses other credentials,
user identities and changes to approved scopes. The host must never substitute
personal credentials after a denial. Revocation blocks subsequent operations.
An access token already issued remains subject to the external server's expiry
and revocation policy.

The [offline integration tests](../../crates/core/src/mcp/oauth/protocol/wag/tests.rs)
verify signatures against the published public key and exercise the MCP client
through simulated egress, including denial after revocation.

### D4, Runtime wiring (discovery + execution)

Two integration points in `crates/core/src/host`:

1. **Discovery**: replace `mcp_tool_definitions: vec![]`
   (`runtime.rs:524`). The runtime resolves effective scoped servers from the
   harness→agent→session overlay (reusing `merge_scoped_mcp_servers`, already
   applied in `config_layer.rs`), runs `everruns-core` (`mcp` feature) discovery for each server
   with `tool_discovery = true`, builds `McpCapability` tool definitions
   (`crates/core/src/mcp/capability.rs`), and feeds them into
   `ReasonInput.mcp_tool_definitions`. Discovery is **live** per turn (a
   `tools/list` per server), matching the control plane's scoped-server
   behavior, which keeps no persisted cache. A per-session TTL cache is a
   listed follow-up.
2. **Execution**: in `execute_act_activity` (`host.rs`), register the turn's
   MCP tools as first-class `Tool`s in the builtin `ToolRegistry` via
   `everruns_core::build_mcp_proxy_tools(&input.tool_definitions, invoker)`. Each
   `McpProxyTool` delegates execution to the host's `McpExecutor` (which
   implements `everruns_core::McpToolInvoker`). The turn's tool definitions
   already include the discovered MCP tools, so no re-discovery is needed, and
   because MCP tools live in the regular registry they are visible to everything
   that introspects it (`spawn_background`, `tool_search`, openai_tool_search
   namespaces, ...). The executor passed to `ActAtom` is just the registry.

Both points hang off an optional adapter hook
(`RuntimeHostAdapter::mcp_executor()` returning
`Option<Arc<everruns_core::mcp::McpExecutor>>`),
default `None`, so hosts that don't configure MCP pay nothing and behavior is
unchanged.

Capability-contributed MCP servers participate in the same runtime path. The
runtime dependency-resolves the effective capability set, collects its MCP
servers as defaults, then overlays explicit harness/agent/session servers by
logical name. A live capability change invalidates that session's discovery
cache, so activation discovers new servers on the next reason boundary and
deactivation cannot retain stale tool definitions. Stdio transport remains
per-invocation: each discovery/call tears down its child process, so removal
leaves no persistent process to disconnect.

> Historical note: an earlier design routed `mcp_*` calls through a separate
> `CompositeToolExecutor` wrapper instead of registering MCP tools in the
> registry. That kept MCP tools invisible to registry-introspecting tools and
> has been replaced by the registry-proxy model above.

### D5, Reuse in worker/server (no duplication)

`worker`/`server` switch their MCP call sites to `everruns-core` (`mcp` feature):

- The worker supplies gRPC-backed server resolution (a `McpConnectionResolver`
  over `get_mcp_server_by_prefix`) and builds an `everruns-core` (`mcp` feature) `McpExecutor`
  from its `mcp_executor()` hook; MCP tools then register into the registry like
  any other host. Resolved credentials are baked into the connection headers, so
  the shared client needs no auth provider.
- `build_scoped_mcp_tool_definitions` calls `everruns-core` (`mcp` feature) discovery instead of
  the local `fetch_mcp_tools`.

The existing worker/server tests (SSRF blocks, SSE parsing, image extraction,
tool-name round-trips) move with the code or are re-pointed, so the safety net
is retained.

## Configuration

Configuration is **only** the existing scoped `mcpServers` overlay from
[mcp-servers.md](mcp-servers.md), no new top-level surface (goal 4). Runtime
embedders use the builder API that already exists
(`HarnessBuilder`/`AgentBuilder`/`SessionBuilder::mcp_servers`,
`crates/core/src/host/builders.rs`). Example, HTTP:

```rust
SessionBuilder::default().mcp_servers(serde_json::from_value(json!({
    "docs": { "type": "http", "url": "https://example.com/mcp" }
}))?)
```

Example, stdio (runtime/CLI builds only):

```json
{ "mcpServers": { "fs": { "type": "stdio", "command": "mcp-server-filesystem", "args": ["/work"] } } }
```

The coding CLI additionally reads a `.mcp.json` from the workspace root (the
same shape) so users configure MCP the way every other MCP client expects.

## Acceptance: example coding CLI

`examples/coding-cli` (`everruns-coding-cli`):

- Enables the facade’s `mcp-stdio` feature, forwarding to core’s `mcp-stdio`.
- Loads `mcpServers` from workspace `.mcp.json` (and/or a `--mcp` flag) and
  passes them to the single-session builder.
- Injects a static/env `McpAuthProvider` for authenticated servers.
- Adds a `/mcp` slash command listing configured MCP servers.
- One-shot smoke: `ercode --print "use the docs MCP tool to ..."` resolves and
  calls an MCP tool.

## Testing strategy (goal 9)

OAuth protocol, callback, and credential-resolver changes select the worker gRPC
identity contracts in PR CI. Refresh fixtures use the current bound grant envelope;
legacy records separately prove reconnection is required before any network request.
The selection lives in [focused CI](../../.github/scripts/ci/focused.py), with the
boundary exercised by gRPC tests.

- **`everruns-core` (`mcp` feature) unit/integration**: against a `wiremock` HTTP MCP server,
  `tools/list`, `tools/call`, SSE vs plain JSON, image extraction, error
  mapping, and SSRF blocks (localhost/private/metadata/IPv6). With `mcp-stdio`
  enabled, a fixture echo MCP process exercises spawn/list/call/teardown.
- **Auth**: a fake `McpAuthProvider` asserts the resolved header reaches the
  transport; the web-OAuth adapter retains its session-secret/connection tests.
- **Runtime**: an in-process runtime + mock MCP server asserts a turn discovers
  an MCP tool, the LLM-sim calls it, and the result returns, closing the
  `vec![]` gap with a regression test.
- **Coding CLI**: `--print` end-to-end against a mock MCP server (HTTP) and a
  fixture stdio server.

## Security considerations

- HTTP transport keeps the existing **DNS-pinned SSRF** contract
  (TM-TOOL-018); no relaxation.
- **stdio is excluded from hosted builds at compile time** and rejected by
  hosted scoped-config validation; the rejection points to Streamable HTTP.
  Stdio executes arbitrary local processes and is only acceptable for
  single-tenant runtime/CLI hosts. New threat-model entry
  documents the boundary.
- Explicit (user-supplied) scoped OAuth servers remain stripped of token
  minting; only capability-contributed servers and the host-injected auth
  provider authenticate.
- Pluggable auth must not weaken the above: providers receive only the logical
  server identity and never the runtime's connection-resolver internals.

## Dismissed alternatives

These record the original extraction decision. Core now admits optional MCP
modules while the default kernel dependency graph remains portable.

- **Put the client in `everruns-core`.** Rejected: pulls HTTP (and, with
  stdio, process-spawn) deps into the crate everything depends on.
- **Runtime depends on `everruns-worker`.** Rejected: inverts the existing
  `worker → runtime` direction and creates a cycle.
- **Gate stdio with a runtime env flag only.** Rejected as the *primary*
  mechanism: ships the code into hosted binaries. Kept only as a secondary
  runtime check; the compile-time cargo feature is the hard boundary.
- **Auth lifetime as a TTL config knob.** Superseded: the real requirement is
  pluggable acquisition for non-web hosts; lifetime/refresh is a provider
  implementation detail.

## Implementation map

| Concern | Location |
|---------|----------|
| Shared module | `crates/core/src/mcp`, core feature `mcp` |
| Transport trait + HTTP impl | `everruns-core` (`mcp` feature) (lift from `worker/src/mcp_executor.rs`, `server/.../service.rs::fetch_mcp_tools`) |
| stdio transport | `everruns-core` (`mcp` feature), `#[cfg(feature = "mcp-stdio")]` |
| Auth provider trait | `everruns-core` (`mcp` feature); web-OAuth adapter in `server`/`worker` |
| Scoped types (`command`/`args`/`env`, `Stdio` variant) | `crates/contracts/src/runtime/mcp_server.rs` |
| Runtime discovery | `crates/core/src/host/runtime/mod.rs` (replace `vec![]`), `crates/core/src/host/mcp.rs` (live per-turn discovery) |
| Runtime execution | `crates/core/src/host/runtime_host.rs::execute_act_activity` (composite executor) |
| Adapter hook | `RuntimeHostAdapter::mcp_executor()` |
| Coding CLI | `examples/coding-cli` (`.mcp.json`, `/mcp`, auth provider) |

## Implementation status

Landed:

- Core’s `mcp` module: `McpTransport` (HTTP with injected egress; stdio
  behind `mcp-stdio`),
  `McpAuthProvider`, `McpClient`, `McpExecutor`/`CompositeToolExecutor`, and
  free `http_*` functions for `&dyn EgressService` callers.
- Runtime (D4): `InProcessRuntime` discovers scoped MCP tools in
  `load_resolved_turn` and routes `mcp_*` calls via the `mcp_executor()` adapter
  hook (default `None` → unchanged for the worker). Builder
  `mcp_auth_provider()`; off-by-default `mcp-stdio` feature.
- stdio scoped config (D2): `ScopedMcpServer` gained `command`/`args`/`env` and
  `McpServerTransportType::Stdio`; the runtime maps stdio servers under
  `mcp-stdio`, and the hosted server rejects stdio in scoped-config validation
  and org MCP-server create/update.
- Dedup (D5/goal 6): the worker's local JSON-RPC client was removed (only
  `McpServerInfo` remains); the control plane's `fetch_mcp_tools` delegates to
  `everruns_core::mcp::http_list_tools`.
- Coding CLI (D8): reads `.mcp.json` (HTTP + stdio), wires servers into the
  session, adds a `/mcp` command.
- Multi-era protocol negotiation (D9): the HTTP transport speaks legacy
  (`2025-03-26`), current (`2025-06-18`), and the 2026 stateless RC
  (`2026-07-28`) through one code path. `McpConnection.protocol_mode` (from
  `McpServer`/`ScopedMcpServer`/`McpServerInfo`) selects the policy; `auto`
  tries stateless-first and falls back to the `initialize` handshake +
  `Mcp-Session-Id`, caching the verdict per server. Every request carries
  `_meta` (client info) and routable headers (`MCP-Protocol-Version`,
  `Mcp-Method`, `Mcp-Name`). Pure pieces in `crates/core/src/mcp/protocol.rs`,
  orchestration in `http.rs`. Contract detail in
  [mcp-servers.md](mcp-servers.md) ("Multi-era protocol support").
- MCP Tasks client (`2026-07-28`, `io.modelcontextprotocol/tasks`): the HTTP
  transport declares the extension on `tools/call` and `tasks/*`, waits for a
  `CreateTaskResult` by polling `tasks/get` (task id in the param and the
  `Mcp-Name` header, the server's `pollIntervalMs` bounded to 250 ms..30 s),
  answers `input_required` through the same URL and form elicitation handlers
  as MRTR (each key once) with `tasks/update`, and sends `tasks/cancel` for a
  task it stops waiting for: wait limit, a question that stands the call down
  for a person, or a dropped call. A rerun creates a new task. Each change of
  the server's `statusMessage` becomes a `tool.progress` event on the call
  (`report_mcp_call_progress`, a task-local the MCP proxy tool scopes around
  the call; server text trimmed and cut to 200 characters). Decisions in the
  header of `crates/core/src/mcp/tasks.rs`; tests in
  `crates/core/tests/consolidated/mcp/tasks.rs`, and against Everruns' own
  `/mcp` in `crates/server/tests/domain/mcp_tasks_interop_test.rs`. stdio and
  the connection-less `http_call_tool` do not declare it.

- Tool parameters as headers (`2026-07-28`, `x-mcp-header`): a server may
  mark `inputSchema` properties with `x-mcp-header`, and every `tools/call`
  must then carry the argument as `Mcp-Param-{Name}` (GitHub's MCP server marks
  `owner` and `repo`). `tools/list` validates the annotations (token name,
  unique case-insensitively, string/integer/boolean only, reachable only
  through `properties`) and drops a tool that breaks them with a warning,
  keeping the server's other tools. The HTTP transport remembers each tool's
  annotations per connection for an hour and adds the headers to the call; a
  value that is not header-safe ASCII goes as `=?base64?...?=`, so an argument
  cannot inject a header (TM-TOOL-068). A `-32020` HeaderMismatch rejection
  re-reads `tools/list` and retries once, and only when the schema changed.
  `Mcp-Name` uses the same encoding, and Everruns' own `/mcp` decodes it.
  Decisions in `crates/core/src/mcp/param_headers.rs`; tests in
  `crates/core/tests/consolidated/mcp/param_headers.rs`. The connection-less
  `http_call_tool` sends no parameter headers.

Remaining follow-up:

- Per-session TTL cache for runtime tool discovery (currently live per turn,
  matching the control plane's scoped-server behavior).

## Failed discovery caching

The host discovery cache distinguishes typed HTTP authentication rejections
from transient transport failures. A 401 or 403 clears that attachment's stale
tools and pauses discovery until invalidation, a new cache, or a changed
configuration. Opt-in shared host services retain that hold across runtime rebuilds. Configuration identities are canonical hashes, including static
credential headers without retaining them in cache keys. Transient failures
preserve previously discovered tools and permit retry after a short cooldown.
Both successful and negative entries share the bounded cache and single-flight
locks. A reload retires in-flight refresh identities so old credentials cannot
restore a failed entry after invalidation.

## Interactive readiness

Interactive Framework hosts may opt into one short wait budget for eager MCP
catalog discovery. Expiry is pending, not failure: bounded background discovery
continues and complete catalogs join subsequent turns. Host services share the
cache across coherent runtime rebuilds, keyed by session and complete attachment
configuration. Reload invalidates this shared cache and fences old completions.
The default remains blocking cold discovery. Deferred reveal, catalog bounds,
authentication holds and transient retry cooldowns retain their contracts.
Readiness inspection is read-only and separates pending, ready, authentication
required and failed states. See the [host-services API](../../docs/framework/host-services.md#mcp-readiness).

## Host readiness API

Embedding hosts (Yolop's `/mcp` view, reconnect and doctor) need per-server
readiness without keeping their own projection of host state (EVE-1342). The
discovery cache stays the only owner of that state; the session readiness API is
a read of it, not a second model:

- One entry per configured server that discovers tools, deferred or not.
  Servers with tool discovery off have no readiness. Servers the runtime cannot
  serve (ambiguous tool prefix, transport missing from the build) report failed
  with a reason instead of disappearing silently.
- Failure reasons are kept with the cache entry, bounded in size because the
  upstream error text is server-influenced, along with the wall-clock time the
  attempt completed. A failed refresh keeps the previous complete catalog, so a
  failed server can still report tools.
- A probe is a host action, not a turn. It skips cached freshness, the transient
  cooldown and the authentication hold, and asks the auth provider again. It
  uses the same per-key single-flight lock as turns. A probe that waited on an
  attempt already in flight takes that attempt's result rather than calling the
  server a second time. A probe may name an unrevealed deferred server: the user
  asked for that connection. The catalog it gets warms the cache but does not
  reveal the server.
- A revision on the cache goes up whenever an attempt starts or finishes or a
  session is invalidated. Hosts poll it or watch it. It is cache-wide, so a
  change can come from another session that shares host services. Hosts re-read
  readiness after each change and do not interpret the change itself.

The API lives on the session, not on `HostServices`, because the servers
configured for a session (harness, Agent, session and capability layers, plus
reveal state) are only known per session. The readiness of a runtime rebuilt
between activations depends on host services that own a shared cache.
Implementation: `crates/core/src/host/mcp_readiness.rs`.
