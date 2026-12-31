---
type: Specification
title: "Injected Capabilities"
description: "Hosted capabilities a controller serves over MCP to whichever data plane runs the session: the definition, session tokens, the Everruns MCP extensions, and the portable runtime boundary."
tags:
  - everruns
  - execution
  - capabilities
  - mcp
  - data-plane
---

# Injected Capabilities

## Abstract

A data plane (a v1 worker, a v2 shard, standalone agentd) runs only **native**
capabilities: files, shell, web, subagents, tasks, schedules, session state,
SQL databases. Capabilities that need the control plane's data (Knowledge,
Memory, Slack actions, Poppy, platform commands, the MCP store, connection
lookups) are **injected**: the control plane serves them over MCP, and the data
plane calls them like any MCP server, with a session token it signed.

This replaces porting each hosted capability into the shard and replaces the
host-call path. One implementation stays on the server; the data plane needs no
code per hosted feature, and agentd can run without the server at all.

## Requirements

### Definition

An injected capability is a declarative capability
([Capabilities Specification](capabilities.md)) plus one MCP server the
controller runs. Its id is `injected:{name}`. Fields beyond the declarative
shape:

- `server.url`: the Streamable HTTP endpoint supplied by the operator-owned
  catalog; tenant declarations cannot redirect a runtime authority.
- `attach`: `on_request` (default, the agent lists `injected:{name}`) or
  `always` (every session whose labels match).
- `match`: session labels that must all match. Empty matches every session.
- `tools`: `prefixed` (default, `mcp_{name}_{tool}`) or `native` (the server's
  own names, so converting a hosted capability does not rename tools agents
  already call).

Hosts collect it as a declarative capability whose MCP server has
`auth_mode: session_token`. Source of truth:
`crates/contracts/src/runtime/capabilities/injected.rs`.

User-authored MCP servers (declarative, plugin, scoped attachments) may not use
`session_token`; validation refuses them. Only a controller registers injected
capabilities.

### Session tokens

The data plane signs one HS256 JWT per call (`typ: everruns-session+jwt`,
5-minute TTL): `sub` session, `grp` the group label value (the organization in
an Everruns deployment), `cap` the capability id, `aud` the configured service audience,
and `act` (RFC 8693, `{"sub": <public user id>, "turn": <input message id>}`)
the person whose message opened the session's turn, and that message, when
one did.
The server verifies signature, `typ`, issuer, audience, `cap` and expiry against
the keys of the data planes it trusts. The audience is the control plane
(`SESSION_TOKEN_AUDIENCE`), not a server URL: a token is scoped by what it
names (session, org, person, turn, one capability), so no address change
invalidates one, and a token for one capability never verifies at another.
Source: `crates/core/src/mcp/session_token.rs` (feature
`session-token`).

THREAT: a session token is a bearer credential for one session in one
organization. It is minted per call and never stored, and the `cap` pin
stops a server from replaying it at another capability. The server resolves every lookup
inside `grp`, so a session id from another organization reads as missing:
every call of the control plane's own servers is refused, before its command
runs, unless the token's session is `grp`'s (`domains/data_plane/calls.rs`). The
data plane vouches for `act` from its own record of who sent the turn, never
from the turn's tools; a server that acts as the person rechecks that they are
a member of `grp`, with their current role, and refuses without one.

A data plane of an Everruns deployment signs with a key derived from its link
key (`dataplane_seal::session_token_secret`), so every executor signs with the
same key and the server derives it from the link key it already holds. A public
key signature proved nothing more here and tied the tokens to Ed25519, which
NIST and CISA ask to replace. The secret is never stored or published: the JWKS
kept with a plane's credentials holds only the public half of the Ed25519 key
earlier versions signed with. The server still accepts that key, so nodes of the
previous version keep working during an upgrade; the token's algorithm must be
the key's own. In the Everruns deployment, each registered plane's keys are
bound to its placement identity. The unverified `grp` is only a bounded routing
hint: the server loads that organization's owning plane and verifies the token
against that plane's key before dispatch. Another plane's key fails even if its
issuer or `kid` claims match. The environment link works only for an unambiguous
single-plane bootstrap; environment JWKS never bypasses organization ownership.
Generic embedded servers may explicitly construct a static verifier. See
[link credentials](data-plane-v2/cp-dp-protocol.md) for configuration and live rename.

### Everruns MCP extensions

The host declares `io.everruns/facts`, `io.everruns/files`,
`io.everruns/hooks` and `io.everruns/ui` under `capabilities.extensions`, only
to session-token servers. A server lists the ones it speaks in the
`everruns://extensions` resource (MCP's stateless era has no handshake to carry
server capabilities):

| Extension | What it does |
|---|---|
| instructions | the capability's system prompt (declarative `system_prompt`, also `initialize.instructions`) |
| facts | `everruns://facts` resource read at turn start, capped at 32 facts of 4 KiB |
| hooks | `everruns/hooks/beforeTool` (allow, rewrite arguments, deny) and `everruns/hooks/afterTool` (replace result or error, add context) for the tools the server subscribed to |
| files | a file tree the host mounts: one method per operation (`everruns/files/read`, `.../write`, ...); `read` and `stat` return an `etag` (content hash) and `write` takes `if_match`; paths are absolute and normal, and the server resolves them inside `grp` and the session's own tree |
| ui | `structuredContent` and `_meta` on tool results, rendered by the host |

A `beforeTool` hook that cannot be reached blocks the call; an `afterTool` hook
that cannot be reached leaves the result unchanged. The serving handler refuses
a file path with `.`, `..` or empty segments before a service sees it, and
turns `if_match` into a compare-and-set on the content the tag names, so a
service implements only the plain operations. Wire types:
`crates/contracts/src/runtime/mcp_extensions.rs`; host side:
`crates/core/src/mcp/extensions.rs`; serving side:
`crates/core/src/mcp/injected_server.rs`.

### Saved-script runtime service

Saved scripts can be declared as a runtime service of an injected capability,
not as model tools. This preserves unattended trigger turns: the shell retrieves
and runs the script without a model call. The generic host adapter targets only
the declaring capability's own session-token MCP server and resolves named
service URL templates from operator configuration. Multiple attached stores
fail explicitly instead of selecting authority by registry order.

Reads act for the session itself. Saves bind to the exact admitted input before
minting a token; requests carry script data and never choose an agent, actor,
organization or turn. The control plane reuses its canonical script handlers,
which select the session's agent, recheck shell settings, resolve the invocation's
current management user and enforce agent-management permission. A revoked
caller remains a refusal visible to the shell.

The dedicated MCP method exports no model tools or general command dispatcher.
Its wire contract and transport-free service boundary live in
`crates/contracts/src/runtime/mcp_saved_scripts.rs` and
`crates/core/src/mcp/saved_scripts.rs`. A configured runtime service never falls
back to the old command path after any error. Retained legacy definitions acquire the service through the operator catalog
during hydration and activation before their durable refresh. The generic runtime
contains no native saved-script command adapter. Standalone hosts can register
a custom injected service and signer, or provide an in-process saved-script
store; missing-service errors identify the required configuration.

### Control plane endpoint

`POST {api}/v1/injected/{name}/mcp`, outside the user-auth stack. It is off (404)
until `INJECTED_CAPABILITIES_JWKS` and `INJECTED_CAPABILITIES_ISSUERS` name the
trusted data planes. Every authentication failure is the same 401. Source:
`crates/server/src/injected/`.

The URLs it hands data planes (and the audiences it checks) use
`INJECTED_CAPABILITIES_BASE_URL` when set, the address data planes reach it on
(a cluster service, `127.0.0.1` locally), including the versioned API prefix
(`/api/v1` by default). An API root such as `/api` gains `/v1`; an explicitly
versioned base keeps its version. Discovery and session-token audiences use
the same normalized endpoint. A shard
trusts its configured control plane's origin (`AGENTD_CONTROL_PLANE`) and skips
the MCP client's private-address check only there.

A capability prefix does not choose a transport authority. Each controller
publishes its current composition as an authenticated operator catalog; a host
loads that catalog separately from tenant definitions. The generic catalog recipe
projects retained declarations during hydration and activation, so existing sessions
remain executable while durable definition refresh catches up. Recipes contain
bounded declarative data, and replace server identities, endpoints and runtime
bindings with operator-owned values on every projection. Presentation selectors
survive repeated compilation without carrying authorization.

The CP persists migrated definitions only after the execution fleet advertises
protocol 5 runtime services. Protocol 4 alone establishes the earlier replicated
command contract and cannot imply support for a later extraction. Executor pulls
advertise support separately; required current or pending definitions refuse an
unsupported Claim even when it bypasses dispatch. The CP refresh worker retains
durable placement/token receipts, bounded concurrency and retry backoff.

`everruns-agentd` is the whole data plane node: the portable Framework
capabilities, the native integrations a product node runs, and the generic
services (provider lease cleanup, the decision-model executor). When linked
(`AGENTD_CONTROL_PLANE`) it loads the controller's runtime catalog itself,
before parsing arguments and authenticated with its link token
(`capability_catalog::fetch_from_controller`); a 404 means the controller
publishes none, any other failure stops startup, and a local
`--capability-catalog` wins. The former `everruns-agentd-hosted` companion was
folded in on 2026-12-25, so every packaged deployment runs the same plain
binary. Product policy, credentials and personal MCP records remain in the
control plane.

A data plane node carries no copy of a capability the server serves whole
(Knowledge, Plugins, Poppy, Slack's actions, Platform, the person's MCP
servers, and the OpenRouter model catalog and workspace, which use the org's
provider key: `register_served_capabilities`). The server rewrites agents it sends
to the served copy, and its runtime catalog maps a bare id to the same target,
so a definition a node meets unrewritten still binds there. Slack's served
definition depends on `slack_model_view`, which stays native on the node.
Every other capability, citations and published views included, runs on plain
agentd; the retired `data_knowledge` and `platform_management` stay registered
there as inert shells so old agents still resolve.

Provider resource cleanup and decision-model execution are explicit
[host services](../../crates/agentd/src/runtime/host.rs). The runtime retains lease
claiming and retry authority; a missing cleaner records a retryable failure
instead of treating a resource as released. Hosted composition supplies the
provider implementations, while explicit per-turn executors keep precedence.
An unavailable decision executor follows core's existing guardrail error policy;
it does not select deployment credentials.

The published product image defaults to `everruns-server agentd`; its separate
`/app/agentd` executable and generic release artifact remain neutral. Compose and
its CLI copy keep the stable `node`, `executor` and `edge` role commands, so they
also run older published images. `everruns-server agentd edge` runs the edge in
process; no shell is required in the distroless image. Runtime-specific typed config and task payloads are gated by
the contracts `runtime` feature, preserving lean provider and sandbox-guest builds.

Runtime scripts, read-only mounts, CLI adapters, knowledge queries and session
spend are explicit declarations against each capability's own signed server.
Discovery and credential authorities come only from validated operator hooks;
agent packages and discovery replies cannot choose another resolver. Per-turn
MCP headers and grants belong to the activation and exact input, with weak lookup
references for per-use OAuth. No native personal-server catalog or global header
map remains in agentd. Source contracts and invariants live in
`crates/contracts/src/runtime/capability_catalog.rs`,
`crates/agentd/src/runtime/services.rs`, and
`scripts/lib/check-agentd-runtime-boundary.sh`.

Operator hooks retain the MCP DNS/private-network and runtime egress boundary.
The Everruns deployment trusts its configured CP origin; a standalone embedder
must explicitly trust any private authority origin through the existing host API.
Merely returning or declaring a URL grants no private-network exception.

THREAT: the exemption follows operator configuration, never a URL an agent,
tool or package names; every other MCP server keeps the DNS-pinned check.

## Runtime composition

The control plane serves hosted tools, Memory files, saved scripts, personal MCP
management, credentials, platform documentation and commands through signed MCP
services. Runtime-only knowledge and spend queries have fixed typed operations;
they do not expose a general command dispatcher. The original command handlers
continue to enforce attachment, membership and current policy on the server.

Agentd contains the portable executor, declarative runtime adapters, typed
approval/egress/helper-model/web-search policy and explicit authority hooks for
session creation and sandbox preparation. Product catalog and embedded assets
belong to the hosted companion; the edge router has its own executable. Dreaming
state and scheduling belong to the control plane and consume the external
session stream and generic scheduling APIs. See [Dreaming](../runtime-resources/dreaming.md).

The source boundary guard rejects native product transport/catalog dependencies
and retired adapters. Signed-handler tests cover authority and original-input
identity; the executable rolling proof covers the independent protocol and fleet
fences. Compilation and running those suites remain release qualification gates.

## Neutral turn discovery

An executor or standalone install can use an operator-declared per-turn MCP
hook for per-turn discovery. The hook's server
identity and URL come from process configuration, never from an agent's
package or an MCP tool argument. The shared
[discovery contract](../../crates/contracts/src/runtime/mcp_discovery.rs)
carries bounded capability hints and the session's recorded MCP layer directly;
identity, group, labels and the exact input message are signed session context.
The callback uses the normal MCP egress service and creates no private-address
exemption. Controller origins retain only their existing explicit exemption.

The control plane serves that neutral contract at its `turn_mcp` capability.
After JWT signature, capability and current data-plane placement checks, it
rederives personal server eligibility from its own session and invocation
records and resolves the supplied session layer against its org catalog. The
capability hints do not authorize anything. The session layer no longer requires
a control-plane-to-data-plane storage read on this path. During the pre-5 roll, old executors retain their existing native behavior; new
executors obtain the same service bindings from the operator catalog.
An explicit hook's refusal or authentication failure never falls back to legacy
discovery or another credential identity.

Discovered headers belong to the activation and are not written to session
storage. Discovery runs once per input message, coalesces concurrent callers,
and expires with the activation. A replacement activation cannot erase another
activation's live grant; a new turn revokes the previous turn's grants even
before its own discovery completes. Per-use OAuth grants remain scoped to the
exact server name and address. A hook returns concrete headers or per-use
grants, not unresolved secret placeholders, catalog references, another session
signer, or executor-local process definitions.

The companion operator-declared credential MCP service uses the closed
[`CredentialCall` protocol](../../crates/contracts/src/runtime/capabilities/injected.rs)
with the same signed session authority. It resolves connection, per-use MCP,
GitHub, service-key, scoped-secret, provider-account and role-authority requests,
with no arbitrary command tunnel. This lets a standalone install use its own discovery and
credential services together. Each external credential lookup is still scoped to
its activation's session and group, and its target comes only from process
configuration. A refusal or transport failure never falls back to CP credentials.
Without an explicit resolver, external credential requests report the missing
configuration. The hosted companion obtains its resolver from the authenticated
operator catalog. Native role queries follow the [Roles request
path](../runtime-resources/roles.md#request-path); an approver query never substitutes
the turn's signed actor or takes identity from ordinary call arguments. A failed
identity-recording step refuses the role query, so missing person records cannot
be reinterpreted as the agent's own authority.

### Platform command and runtime namespace services

`injected:platform_chat` serves the existing Platform command tools on the
controller, using the same native/default/shell configuration, skill contributions,
documentation tree, and canonical command dispatcher as native workers. Its MCP
operations are the concrete tools, not a general control-plane command tunnel.
The verified session token supplies organization, session, initiating person and
persisted input; the dispatcher rechecks current capability attachment, membership,
feature flags and each command's policy. Tool failures retain ordinary ToolError
semantics. An unattended turn cannot select an acting person through arguments.

Controller-owned definitions may declare readonly file mounts and CLI bindings
against their own session-token MCP server. The data plane mounts those roots via
the generic files extension and forwards that CLI's string parameter. Native tool
names retain their exact namespaced MCP route internally, with collision checks;
remote metadata never selects a different route. CLI metadata names a real string
schema field and a bounded command token. A controller-declared runtime-only CLI is
part of the visible `bash` namespace, while ordinary model tools keep their own
operation scope. Both routes run the nested pre-tool policy, schema check and
post-tool hooks; approval stops and the 50-call budget are shared with `tools` and
saved scripts in that shell call. Missing nested policy refuses dispatch.

The control plane owns the embedded documentation and operation catalog. New
executors project retained bare references through authenticated catalog recipes
while durable refresh runs; they contain no native Platform worker adapter.

### Fleet rollout and durable declaration refresh

Deploy protocol-5-capable control-plane producers before finalizing protocol 5
on the data plane. A mixed pre-5 fleet continues to receive legacy persisted
shapes. Protocol 4 alone proves no support for this extraction. New executors
may project those shapes locally without replicating a required-runtime shape,
so old executors can continue to claim legacy work during the roll.

Readiness requires finalized 5 on every registered shard and fresh, same-leader-
term observations of supporting executor capacity. Busy executors count; zero
capacity, old advertisements, expired observations and a newly elected leader
without a fresh supporting poll fail closed. Every executor sends receipts while
busy. In-node execution is supporting capacity in the new binary. A new gateway
alone grants no capability.

Required definitions, config packages, moved/restored images and supporting
Claims require protocol 5. Dispatch filters unsupported executors, and replicated
Claim checks both current and pending definitions even when a caller bypasses
pull dispatch. Legacy Claims default to false. The baseline-4 executable pin is
intentionally fail-closed until the protocol-4 release commit exists; the rolling
proof must run against that exact binary before release.

The CP records a durable, monotonic protocol floor before publishing its first
required shape. A temporary loss of ready capacity after failover blocks refresh;
it never republishes a legacy definition. All control-plane producers must stay
compatible after activation. Old control-plane writers are not supported after
protocol-5 finalization: database constraints reject malformed runtime-policy
rows and floor downgrades, while data-plane preflight rejects full replacements
that drop an existing runtime profile or typed policy before any state mutation.
Legitimate monetary deltas and optional capability removal preserve that profile.
Restore reprojects historical definitions through the current operator catalog.
Config delivery does the same for stored agent packages: a publish first delivers
what its org still owes, so one package stored before protocol 5 would otherwise
be refused on every pass and keep the whole org's agents from publishing.

Existing session definitions refresh durably from canonical CP records in four
waves of at most four jobs per pass. Each immediately running job has a 30-second
deadline under a 90-second lease. Placement/session/token receipts complete only
after delivery and while their lease remains live. Stale workers fail CAS,
crashes are reclaimable, and unsupported fleets back off. A rename carries
receipt identity; retirement removes only these migration receipts. The transient
catalog projection preserves existing sessions until their durable conversion.
Concurrent refresh claimers serialize their short database claim transactions so
each sees previously committed receipts before selecting its own bounded batch.

### Conversation sender

An operator-owned declaration can install one typed `conversation_sender` runtime
service. It supplies the existing explicit `send_message` host extension, including
file bytes and `reply_to`; generic agentd contains no channel, bot credential or
product dispatch. The signed session token fixes the tenant, session and exact
admitted input/actor. The request cannot select those identities, a channel or an
endpoint. Only the declaration's own authenticated MCP server can answer. Refused,
unavailable or malformed receipts never fall back to apparent local delivery;
ambiguous delivery errors tell the agent not to resend blindly.

The CP composes its sender only into persisted protocol-5 definitions. The
operator download omits this new Always service from transient pre-5 hydration,
so an active-4 legacy definition never emits the new service or claims its new
provenance contract. After activation the durable floor keeps the contract in
force through temporary capacity loss. Request buffering authenticates first
and permits at most 12 MiB only for the operator-declared sender, preserving the
existing eight-MiB attachment budget without widening other injected services.

Domain, MCP and internal injected command contexts retain the host's configured
outbound egress service. An API wrapper's own transport setting cannot substitute
for the service bound to the command context: losing that service would silently
select a direct provider transport. The shared [context factories](../../crates/server/src/api/mcp_endpoint/context.rs)
keep this policy consistent across these entry points.

The CP reuses its current canonical action dispatcher and Slack authorization:
structural session/channel ownership, current tenant/agent/liveness, signed
ingress, trusted earlier `reply_to`, newest steering input and automatic wake
binding semantics remain in one implementation. V2 lookups page the canonical
journal under a deadline with bounded memory. A reserved metadata key alone is
never authority. CP admission encrypts/authenticates a versioned envelope using
its rotating storage KEK, binding org, session, message id and a canonical digest
of exact content, metadata and external actor. The controller decrypts and
rechecks those bindings before restoring server-authored provenance. Forged JSON,
copied envelopes with another message/session/content/target and missing keys
fail closed. Existing KEKs must remain readable for retained inputs. Ordinary
CP clients cannot supply the reserved envelope; the public generic gateway does
not forward caller metadata. agentd's `/install/v1` and shard admissions remain link-
authenticated operator surfaces. The opaque proof is verified even on those paths.

Messages and channel-host admissions use the same placement-gated sealer, including
scheduled channel inputs under their stable occurrence identity. The channel port
supplies its server-authored origin and participant provenance; an old message
stamp is removed before binding, while host-owned origin and sanitized causal
context remain with the input. Channel streams retain no control-plane reference.

Before sending an input to another journal, CP durably retains one exact encrypted
stamp per tenant, session and message identity. Its comparison digest covers the
canonical **full** envelope, including CP provenance: identical and concurrent
retries reuse the first ciphertext, while changed business input or authority
conflicts. The input metadata projection excludes only the two top-level shared
causal telemetry keys, matching the admission kernel; changed valid trace hints
therefore replay the first immutable input and its original causal context.
Nested business metadata and the entire CP provenance object remain bound.
Earlier exact-input seals remain readable; this CP projection changes no DP/Raft
fingerprint behavior.
This receipt commits independently of a surrounding request transaction, so an
uncertain remote admission followed by local rollback cannot reseal the retry.
The stamp keeps the existing wire shape and requires no DP fingerprint or Raft
protocol change. It remains immutable for the session lifetime, including after
soft deletion; hard deletion cascades with its owner. It is an explicit immutable
exception to at-rest re-encryption: changing bytes would invalidate the remote
admission's fingerprint, so retained KEKs must remain configured. The SQL owner
requires a committed same-tenant live session before any external admission.
See [receipt storage](../../crates/server/src/storage/repositories/data_plane_input_provenance.rs)
and [retry regressions](../../crates/server/src/domains/messages/trusted_provenance/retry_tests.rs).

Sources: [neutral contract](../../crates/contracts/src/runtime/mcp_conversation.rs),
[generic adapter](../../crates/agentd/src/runtime/conversation.rs),
[CP producer/verifier](../../crates/server/src/domains/messages/trusted_provenance/mod.rs),
[canonical lookup](../../crates/server/src/channels/slack/actions/canonical_inputs.rs).

## Workload identity for remote MCP

The [workload service](../../crates/server/src/injected/workload/mod.rs) is opt-in.
It proxies allowlisted tools through the [runtime WAG provider](../integrations/runtime-mcp.md).
The signed session selects the organization and session. The control plane
resolves the current agent, service virtual user, ingress and approved history
revision again on each operation. Child sessions, configuration overrides,
and mismatched or revoked approvals receive no authority. No external token
is delivered to the model, executor, or durable history.

Operators choose one mode across all replicas. File mode uses deployment-owned
keys and bindings. In [managed mode](../../crates/server/src/injected/workload/admin.rs)
the public API base and canonical organization ID fix each issuer. An admin
creates the first key on demand. Before that, signed session discovery returns
no tools and writes no activity. There is no per-organization deployment list. Interactive
administrators must retain current membership and admin privileges. They can
approve one reviewed policy per agent and must revoke before replacing it.
The [key store](../../crates/server/src/injected/workload/managed.rs) binds
encrypted material to issuer and key ID. Rotation serializes across replicas
and retains only the retired public key during overlap. Issuance records
precede transmission. Management mutations commit with their activity record.
These records include identifiers and outcomes, excluding assertions, tokens,
arguments and results. Disabling the platform setting suspends existing approvals.

A remote server can only describe tools at the approved
destination. The binding restricts which tools are exposed and the remote
authorization server remains responsible for enforcing data access. The
[operator guide](../../docs/integrations/mcp-credentials.md) describes setup
and the [integration test](../../crates/server/src/injected/workload/tests.rs)
covers a signed session through the router, database and simulated partner.
