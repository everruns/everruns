---
type: Specification
title: Control plane and data plane protocol
description: "The HTTPS and JSON contract between the control plane and a data plane: config stream, org admin, feed, spend allowances and org tokens."
tags:
  - execution
  - data-plane-v2
  - protocol
---

# Control plane ↔ data plane protocol

Status: approved 2026-11-09; implemented in plan step 7 (2026-11-11). Part of [design.md](design.md) (data plane v2). The wire types are `everruns_contracts::dataplane`, and sealing is `everruns_contracts::dataplane_seal`. The data plane side is `crates/agentd` (`gateway_dp.rs`, `node_control.rs`, `org_token.rs`), and `crates/agentd-testkit/src/fake_cp.rs` is a fake control plane for shard tests. The control plane side is the server's `domains/data_plane` (outbox, feed, allowances, org tokens) and the operator CLI `everruns-server dataplane`.

## Shape

| Channel | Direction | Carries | Delivery |
| --- | --- | --- | --- |
| **Config** | control → data | Full agent definitions, tenant secrets and connections, tenant policy | Per-org versioned stream from an RDS outbox, retried until acknowledged |
| **Org admin** | control → data | Enable, suspend, resume, export, delete an org | Idempotent commands with a status to poll |
| **Feed** | data → control | Usage, session summaries, refreshed tokens, org events, health | Batched, at least once, deduplicated by cursor |
| **Keys** | data ← control | Public keys that verify org tokens | The data plane pulls JWKS and caches it |

**Transport:** HTTPS with JSON bodies, mTLS between the planes (until step 10, a bearer token per registered plane: encrypted operator-configured credentials on the control plane, `AGENTD_DP_TOKEN` on the data plane, checked on both sides). The link token is accepted only in `Authorization: Bearer`; org-token headers and cookies cannot authenticate the link. This is the same stack as the public `/v1` API (axum, serde types, OpenAPI). Traffic is low volume (config on edits, feed batches about once a second), so nothing here needs streaming. Both sides serve an internal `/dp/v1` prefix that the edge router never exposes publicly.

A node started with `AGENTD_CONTROL_PLANE` refuses to start without
`AGENTD_DP_TOKEN`, `AGENTD_JWKS_URL`, and at least one nonempty
`AGENTD_DATA_PLANE` id. An edge also requires a data-plane id; an install
gateway requires its link token for outbound shard requests even when TLS
requires client certificates on its inbound API.
Standalone `serve` supplies its own internal token. Node-only `/shard/*`,
`/raft/*`, and `/metrics` routes require that token in `Authorization: Bearer`; the shard
nodes, gateways, executors, and inspector send it on fleet requests. An
install mounted on a node requires the fleet token on both its namespace API
and its node-report routes (`/install/v1`); the temporary peer-token compatibility mode
never applies to those routes. `/health` remains open. Hosted nodes still
require a private network because the shard routes share the gateway listener; moving them to a separate internal listener
is a further isolation step.

The control plane builds its link context once in API state, including the
parsed link settings and pooled HTTP client. Its namespace API and stream
requests and injected calls share that context; an invalid link configuration remains unavailable
until the server restarts with corrected settings.

Each registered plane has its own wrapping key and link token. Operators set them
with `everruns-server dataplane link-credentials <id>`, passing a JSON object with
`dp_key` (base64) and `token` on stdin, never command arguments. The control plane
stores private material under its encryption service and keeps token hashes and
public signing JWKS for authentication. Keys and tokens cannot be reused across
independent planes. Configure the matching key/token on that plane before enabling
organizations; changing them requires coordinating both ends. Injected service
registration is loaded at startup, so restart the control plane after configuring
its first credentials if it previously served no injected capabilities.

The environment link is a bootstrap for exactly one plane and only while no
explicit credentials exist. That plane is the only one holding live
organization placements, or the only registered plane while none holds any. A
renamed plane's kept former row, or a registered plane without organizations,
does not make it ambiguous: such a plane cannot gain organizations through the
environment link, because enabling one needs that plane's own link first.
Materialize the sole plane's credentials before placing organizations on
another plane; an ambiguous legacy fleet must receive fresh, distinct
credentials. The shared environment key cannot silently become another
plane's authority. Feature discovery may use the bootstrap token independently,
but it grants no organization access. The documented live rename first materializes
legacy credentials, then moves the existing authority and records explicit old-name
aliases; it never combines independent authorities.

Incoming link tokens resolve to the registered plane before feed or allowance
handling. A feed's plane label must match that identity or its rename alias, and
cursor namespaces are allocated atomically per authenticated plane, so independent
fleets may use the same local shard name without advancing each other’s cursor.
Single-plane legacy positions and live-rename cursor identity are preserved. Usage, summaries, listener events,
warehouse exports and health populations accept only organizations placed on that
plane. Foreign records advance their cursor without affecting another organization,
so valid siblings continue. Usage attempt identities are organization-scoped;
legacy unscoped attempts remain deduplicated only within their original org.
Summary updates retain the existing row's organization. Feed custody and its authenticated source cursor now commit atomically. The
acknowledgment means the control plane owns a durable inbox record; it does not
wait for listeners, warehouse storage, spend-hold HTTP calls or subagent
reconciliation. Those records survive request cancellation and server restart.
Core monetary/projection work and external effects have independent, leased
per-organization lanes. One org's failing record cannot hold another org's
acknowledgment or billing. Capacity exhaustion remains explicit backpressure:
nothing advances when the inbox cannot take custody.

The Everruns platform edge (crate `everruns-edge`) runs as its own
`everruns-edge` binary (also `everruns-server agentd edge`); generic agentd does not contain its
token-exchange or Platform command router.

**Session traffic is not part of this protocol.** Messages, SSE and webhooks normally go from the edge router straight to the data plane. Messages that refer to uploaded images or files go through the control plane first, including messages sent through the command transport: it owns those upload records and must copy them into the session before the data plane admits the message. If the control plane is down, running sessions continue; edits, new orgs, and messages with new uploads wait until it is back.

**Placement is not part of this protocol either.** The control plane only says which data plane an org uses. Inside the data plane, any shard may host sessions of any org, and sessions move freely between shards (see "Placement" in [design.md](design.md)).

Allowance retries belong to the authenticated organization as well as their
opaque request identity. Reusing another organization's legacy global identity
refuses the transaction, including attempted settlements, without exposing its
grant.

## Endpoints

Served by the data plane, called by the control plane:

| Method and path | Body → reply | Notes |
| --- | --- | --- |
| `GET /v1/capabilities` | → the install's features | Authenticated feature discovery. New secret source kinds are sent only after the data plane advertises them. |
| `GET /v1/stream?shard=N` | → feed records | The feed, read by the control plane (`stream_pull.rs`), at least once, deduplicated by `(source, incarnation, index, ordinal)` |
| `PUT /v1/namespaces/{org}` | `{ key, stream_events, open, max_running_turns }` → the namespace | Enable the org (its data key), its taps, suspension (`open: false`); a property left out keeps its value |
| `PUT`/`DELETE /v1/namespaces/{org}/agents/{id}`, `.../secrets/{name}`, `.../settings/{key}` | the item → its revision | The org's config, one item per call, from the control plane's outbox (`namespace_sync.rs`); agentd numbers each push itself |
| `POST /v1/namespaces/{org}/sessions[?dry_run=true]` | `{ id, agent_id \| agent, servers, shard, ... }` → the session | The control plane's `POST /v1/platform/sessions` for an org on agentd; idempotent by `id`. `dry_run` runs every check a create does without placing it. `shard` pins placement (operators, tests) |
| `POST`/`GET /v1/namespaces/{org}/sessions/{id}/commands/{name}`, `.../reads/{name}`, `.../history`, `.../sse` | per command | The declared session commands and reads (`contracts/src/session_commands.rs`) |
| `POST /v1/namespaces/{org}/config/unknown` | `ConfigKnown` → `ConfigDiff` | After a control plane restore: the control plane sends the revisions it knows, and the data plane answers with the agent revisions, secrets and connections it holds beyond them. A POST because the known set can be larger than a query string. On the namespace API since 2026-12-25 |
| `POST /install/v1/feed/replay` | `FeedReplay` → `{ command_id, resent }` | Ask a shard to resend feed records from the shipped log (30 days) to its install; fleet token only |

The private `/dp/v1/orgs/...` routes (per-version config push, org enable,
state, export, delete and command status, and the org session routes) were
removed on 2026-12-25: the namespace API above replaced each of them, and an
export has no HTTP route (operators read the store).

For config push and session creation, a non-success response includes the
data plane's bounded error body in the control plane error so operators can
distinguish a rejected command from a transport failure.

Move and fork storage imports negotiate batch support before using the
registered `storage-batch` session command. Missing discovery or an absent
feature retains single-key writes; authentication and transport failures
are errors. Batches bound encoded bytes and operation count and accept
only retry-safe sets. The gateway verifies org/session ownership and all
key, value and sealed-secret bindings before expanding the batch into
existing Raft commands, so old shard voters can still apply it. See the
[command registry](../../../crates/contracts/src/session_commands.rs) and
[gateway validation](../../../crates/agentd/src/gateway/storage_batch.rs).

Served by the control plane, called by the data plane:

| Method and path | Body → reply | Notes |
| --- | --- | --- |
| `POST /v1/injected/{name}/mcp` (well-known, under the data plane's `AGENTD_CONTROL_PLANE`) | MCP JSON-RPC with a session token → MCP reply | What a session's tools ask the control plane at call time: its injected servers (`injected::CONTROLLER_SERVERS`: credentials, platform commands, the person's MCP servers, Memory files). The executor signs the token; it names the session's org and, from the session's own record, the person who sent the turn the call acts for. The control plane runs the v1 worker command behind each call (`domains/data_plane/calls.rs`). Org settings never cross this way: they come with the org's pushed config |
| `GET /.well-known/jwks.json` | → JWKS | Cached by verifiers with a bounded lifetime; refreshed on unknown `kid` |

The control plane serves no node-report routes. Since 2026-12-31 a node
delivers its feed, Health and spend questions only to the install it runs
under (`node --install`), on cluster-internal `/install/v1/...` routes
behind the fleet token (`contracts/src/dataplane.rs`, `install/stream.rs`);
the former `/dp/v1/feed`, `/dp/v1/feed/health`,
`/dp/v1/tenants/{org}/allowances` and `/dp/v1/capabilities` routes on the
server are gone, and a node refuses `AGENTD_CONTROL_PLANE` without
`AGENTD_INSTALL`. The `everruns/dp/v1/...` labels inside sealed secrets and
session-token keys are cryptographic domain labels, not routes, and stay.

## Event-pointer custody and rolling compatibility

Referenced events read from the original authenticated inbox plane with its own
link credentials, even after organization placement changes. The raw shard,
original incarnation/feed position, branch and manifest digest bind the read;
the CP cursor is never a DP source. A present reference never falls back to
mutable history on missing manifests, unsupported readers or authentication
errors. Pending custody restricts organization/original-plane removal; explicit
rename aliases preserve the same logical plane.

Legacy pointers stay unacknowledged until paged effects finish. Completed work
beyond that prefix remains as durable receipts, excluded from claims, until a
source retry advances Ack and retires it. This prevents duplicate usage/effects
without copying a whole long history into the inbox. Legacy source-prefix
blocking remains until escrow is supported; fast Ack requires a proper immutable
reference. Independent rolls retain the old inline ingress limit and HTTP 413.

Event pages stream to unlinked temporary files. Two spool/decode slots,
deadlines, declared-length disk reservation and incremental row/byte checks
bound work. Manifest canonical-row bounds are checked when provided. One
oversized event still travels alone: 17 MiB is valid and listeners/warehouse
receive its complete payload. Memory includes that one-event exception, rather
than a constant 4 MiB promise. `CP_FEED_SPOOL_DIR` optionally selects the temporary
filesystem; errors, cancellation and disk-full release temporary resources and
retain unfinished custody. Temporary spooling is not durable history ownership.

Source: `crates/server/src/domains/data_plane/feed_custody.rs`, `feed_page/mod.rs`
and `storage/repositories/data_plane_feed_inbox.rs`.

## Types

```rust
// Shared crate, serde, published as OpenAPI. Unknown fields are ignored on read.

struct ConfigUpdate {
    epoch: u64,             // control plane epoch; a restored control plane starts a new one
    version: u64,           // monotonic per org within an epoch, assigned by the outbox
    base_version: u64,      // 0 = full snapshot; otherwise must equal the applied version
    changes: Vec<ConfigChange>,
}

#[serde(tag = "kind")]
enum ConfigChange {
    Agent(AgentDefinition),     // a new revision of one agent
    Secret(SealedSecret),       // tenant secret store (provider keys, connection tokens)
    Connection(Connection),
    Policy(TenantPolicy),
    Removal { of: String, id: String }, // running turns keep the revision they started with
}

/// A fully resolved agent: everything a turn needs. The data plane does not
/// know harnesses, org defaults or capability settings; the control plane
/// resolves them with the platform's existing code. An edit to a harness or
/// the org default model makes the control plane send new revisions of
/// every agent it affects. Stored in S3; announced on the change stream as
/// "agent A is now at revision R"; executors cache by (agent_id, revision);
/// a turn records the revision it ran with.
struct AgentDefinition {
    agent_id: String,
    revision: u64,          // monotonic per agent
    format: u32,            // agent package format version
    package: Value,         // instructions, model, provider, capabilities and settings,
                            // MCP servers, tools, members, egress rules;
                            // secrets only as SealedSecret ids
}

/// AES-256-GCM under the org data key. Shards store ciphertext only; executors
/// unwrap the data key through KMS and decrypt in memory.
struct SealedSecret { secret_id: String, revision: u64, ciphertext: Base64, nonce: Base64, data_key_id: String,
                      source: "stored" | "env" | "resolve" /* optional, default stored */ }

`stored` keeps the v1 secret AAD for existing ciphertext. `env` and `resolve`
use source-specific v2 AAD, so changing or removing the source field fails
authentication. Only a standalone install emits these external sources; it
must upgrade its executors before pushing them. Former in-band marker records
are read as stored values and must be pushed again.

struct Connection {
    connection_id: String,
    kind: String,           // mcp_oauth | github | slack | ...
    settings: Value,
    token_secret_id: String,
    refresh_owner: RefreshOwner, // DataPlane | ControlPlane
}

struct TenantPolicy {   // the org, seen by the data plane only as a tenant
    limits: Limits,         // safety nets only: per-shard caps, file quotas
    egress: EgressPolicy,   // allowlists, caps, kill switch
    placement: PlacementPolicy, // Shared (default) | Dedicated { pool }
    features: Vec<String>,  // enabled feature stages
}

#[serde(tag = "result")]
enum ConfigAck { Ok { applied_version: u64 }, AlreadyApplied { applied_version: u64 }, NeedFullSnapshot { applied_version: u64 },
                StaleEpoch { epoch: u64 } }   // update from an older control plane epoch; refused

/// After a control plane restore: what the data plane holds that the restored epoch doesn't.
/// An operator re-imports or drops each entry before the new epoch's full snapshot applies.
struct ConfigDiff { agents: Vec<(String, u64)>, secrets: Vec<(String, u64)>, connections: Vec<String> }

struct OrgEnable { command_id: String, wrapped_data_key: Base64, data_key_id: String, policy: OrgPolicy }
struct CommandAck { command_id: String, accepted: bool, error: Option<String> }
struct CommandStatus { command_id: String, state: String, progress: Option<f32>, error: Option<String> }

struct FeedBatch {
    data_plane: String,
    source: String,         // the shard that produced the records
    incarnation: u64,       // bumped when the shard is rebuilt from a restore
    records: Vec<FeedRecord>, // ordered by (index, ordinal)
}

struct FeedRecord {
    index: u64,             // Raft index of the entry that produced it
    ordinal: u32,           // position among the records of that entry (one entry holds
                            // many batched commands, and a command can emit several records)
    org_id: String,
    at_unix_ms: i64,
    #[serde(flatten)] record: Record,
}

#[serde(tag = "type")]
enum Record {
    Usage { session_id: String, turn_id: String, attempt_id: String, // one record per provider
            // call attempt; a retry that bills again is a new attempt
            unresolved: bool, // process died before usage came back; reservation stays held
            agent_id: String, agent_hash: String,
            provider: String, model: String, input_tokens: u64, output_tokens: u64,
            cached_tokens: u64, cost_micros: i64, kind: String /* model | tool | sandbox | egress */ },
    Session { session_id: String, session_version: u64, // monotonic per session, carried across
                                                        // moves; an older version never overwrites a newer one
              agent_id: String, title: String,
              status: String /* idle | running | waiting | failed | deleted */,
              created_unix_ms: i64, last_activity_unix_ms: i64, turns: u64, cost_micros: i64 },
    SecretRefreshed { secret_id: String, revision: u64, ciphertext: Base64, nonce: Base64, data_key_id: String },
    ConfigApplied { version: u64 },
    OrgEvent { kind: String /* budget_exhausted | limit_hit | suspended */, detail: String },
    // One per shard per finished minute, no org (org_id ""): proposed by the Raft leader,
    // population from replicated state, node figures from the leader's poll of members.
    // The control plane keeps the first per (shard, minute); see operations/monitoring.md.
    Health { sessions: u32, running_turns: u32, lag_ms: u32, minute_unix_ms: i64, queued: u32,
             resumed_turns: u32, forwarded: u64, term: u64, leader: String, nodes: u32,
             nodes_answering: u32, rss_peak_bytes: u64, memory_limit_bytes: u64,
             cpu_peak_cores: f32, cpu_limit_cores: f32, admit_p99_ms: u32, ship_lag_p99_ms: u32,
             orgs: Vec<OrgHealth /* org_id, sessions, running_turns, queued, agents_working */> },
}

struct FeedAck { source: String, incarnation: u64, stored_through: (u64, u32) } // (index, ordinal)

struct AllowanceRequest {
    request_id: String,
    shard: String,
    incarnation: u64,
    want_micros: i64,
    settlements: Vec<GrantSettlement>, // usage against earlier grants since the last request
}
struct GrantSettlement {
    grant_id: String,
    used_micros: i64,       // cumulative actual cost charged to this grant
    reserved_micros: i64,   // still reserved by operations in flight
    closed: bool,           // final: nothing more will be charged; the rest returns to the balance
}
struct AllowanceGrant {
    grant_id: String,       // reserved in the ledger when issued
    granted_micros: i64,    // 0 = budget exhausted or a policy stops spending
    spend_until_unix_ms: i64, // after this the shard stops spending from it; the money is
                            // released only by a closed settlement, never by time
    reason: Option<String>, // budget_exhausted | ask_to_continue | suspended
    per_call_micros: Option<i64>, // the most one provider call may reserve; the shard's
                            // default when absent (additive, step 6)
}
```

## Runtime authority and typed policy

Delegation uses an operator-installed `RuntimeAuthority` hook, exported by the
controller's runtime catalog. The generic executor knows only two typed
decisions: detached-session authorization and child sandbox preparation. It
never selects a resolver URL from an agent/session declaration and has no
arbitrary command transport. The signed context fixes the parent, tenant and
exact input actor; body identity/operation fields are rejected. Ordinary child
preparation can act as no person. Detached preparation is input-bound and the
controller rechecks the current management permission before recording or
pinning the peer. The controller retains identity, membership, connection
resolution and budget-root authority. Refused, unavailable and malformed
answers do not fall back to another service. See
[`RuntimeAuthority`](../../../crates/contracts/src/runtime/runtime_authority.rs).

Approval (including each owner's personal restrictions), egress grants, helper
models and web-search defaults arrive as one typed `RuntimePolicy`, not magic
connection identifiers. The directory replaces this policy whole, so revoked
grants and removed people disappear together; a full snapshot cannot retain an
omitted policy. Only the recorded session owner selects personal restrictions.
An unreadable policy fails approval/search/helper lookups and never grants
egress; an absent policy on a standalone host retains the existing absent-host
behavior. No connection or credential fallback supplies a missing policy.
Controller-owned legacy connection projections remain only for old deployments.
See [`RuntimePolicy`](../../../crates/contracts/src/runtime/runtime_policy.rs).

Initial typed policy publication requires protocol5 and the finalized fleet
runtime feature. After negotiation, its durable plane floor keeps policy
revocations and config delivery active through temporary executor-readiness
loss. CP-owned typed policy rows created before that floor keep the settings sync
owed until the current plane negotiates; an org-keyed policy is not proof
about a different destination after a move. User-authored org settings cannot
supply that proof. New runtime capability attachment still requires fresh
supporting capacity.
Before attaching a new runtime-bearing definition (including an existing
session's refresh), the controller synchronizes and delivers the typed policy.
Old4 deployments keep their legacy projection and executors until that boundary;
a portable declaration that carries no new wire data can still use a legacy
claim. Runtime declarations, policy config and supporting claims cannot be
emitted before5. Operator catalog endpoints retain normal runtime egress and
DNS protections; a private service needs an explicit trusted origin, never an
agent-provided exemption.

## Authenticated conversation input provenance

Protocol-5 persisted runtime definitions can install a neutral conversation
sender. Before finalization the CP keeps its operator hydration catalog's Always
sender absent and admits the legacy wire unchanged. After protocol5 readiness,
the CP's normal message producer attaches an opaque authenticated input envelope;
the durable runtime floor retains that behavior during failover/capacity loss.
The envelope is an AES-GCM value under the CP's existing rotating storage KEK,
not a tenant or executor signing key. Its domain, organization, session, message
id and canonical digest bind content, metadata and external actor before the CP
accepts its stored server-authored provenance. A caller-controlled reserved key
alone is insufficient. Copying a valid envelope to another input or changing its
Slack/thread metadata cannot authorize delivery. Restores/moves keep the exact
input and proof; retained history needs the corresponding old CP KEKs, as for
other encrypted retained data. See [conversation sender](../injected-capabilities.md#conversation-sender).

The canonical CP dispatcher still owns reply/thread resolution. A trusted earlier
reply reference stays in that earlier thread; an automatic turn in a requester-
bound conversation posts top-level. Public gateway admission excludes arbitrary
metadata, while private CP/fleet input routes require link authority. No new
provenance value is trusted solely because a data plane persisted it.

## Org tokens

The edge router and gateways check a JWT signed by the control plane (ES384, a P-384 key). The keys come from `/.well-known/jwks.json`, which the data plane fetches and caches. No call goes back to the control plane per request.

| Claim | Meaning |
| --- | --- |
| `sub` | user id or API key id |
| `org` | org id |
| `dp` | data plane id (the edge routes on this) |
| `scope` | roles and scopes (`sessions:write`, `admin`, ...) |
| `exp` | short: about 10 minutes |
| `jti` | token id, for audit |

A gateway requires org tokens when `AGENTD_JWKS_URL` is set. `sessions:write` lets a caller create sessions in its own org and drive them, and a session of another org answers as missing. `admin` is for operators and is never minted by the control plane. Verifiers accept ES384 with a P-384 key and, for keys of earlier versions, EdDSA with an Ed25519 key; each key verifies only its own algorithm, and other key types in a mixed JWKS are ignored. The gateway refreshes on an unknown `kid` or an expired JWKS, with at least 10 seconds between attempts. After five minutes without a usable refresh, remotely sourced keys expire and the gateway answers 503 until it refreshes successfully.

Why ES384: NIST and CISA asked on 2026-12-30 to move off P-256 and Ed25519 quickly and still approve P-384, and our JWT library cannot sign with ML-DSA yet. A control plane that finds an active Ed25519 key retires it on the next issuance and creates a P-384 one. The retired key stays published for a day, so tokens it signed keep working and nobody signs in again. In an install where the edge and gateways upgrade separately, upgrade them before the control plane: an earlier version refuses ES384 tokens. Until the control plane follows, it refuses the HS256 [session tokens](../injected-capabilities.md#session-tokens) of upgraded executors, so do both in one maintenance window.

For a compromised org signing key, finish upgrading the control plane, edge and gateways before running `everruns-server dataplane revoke-org-signing-key <kid>`. The control plane stops issuing with that key and omits it from JWKS immediately. The next issuance or JWKS request creates a replacement if needed. Verify that the old key is absent from the published set and that new tokens work. The cache lifetime bounds continued acceptance of the old signer for new verifications, even if the refresh fails. Existing streams already admitted by a gateway are outside that bound. Keep the JWKS path free of intermediary caching and reapply any revocation lost during database recovery.

The edge is an ordinary client of agentd's public session API: it knows one agentd URL (`AGENTD_EDGE_AGENTD`, a node or a Service over the ready nodes), never the fleet's shards, and sends each call with the caller's org token as its bearer. A fleet's nodes (`node --install`) take such a namespace token on session routes only (`/v1/sessions/{id}/...`, a workspace's files); every other node route, and an `admin` token, still needs the fleet token. "No such session" from agentd is per org, so the edge caches it per token and sends the call to the control plane, which refuses it as it would any session the org does not hold.

The browser and CLI need no token code: the edge exchanges the caller's own credential (console cookie, API key, or bearer token, with `X-Org-Id`) for an org token at the control plane's `POST /v1/platform/auth/token`, caches it by a hash of the credential, and fetches a fresh one halfway through a short life or a minute before expiry. "Not on a data plane" (409) is cached for a minute. The exchanged-token and unknown-session caches each keep at most 10,000 recently used entries. A caller may also send an org token itself (`X-Everruns-Org-Token`, the `everruns_org_token` cookie, or a bearer JWT signed by a `dpk_` key); the edge checks it and refuses an expired or forged one rather than falling back to another credential. **API keys** are long-lived, so exchanging them for a short token means revoking a user or key takes effect within the token lifetime. A suspended org is pushed through the org state endpoint, so suspension is immediate while the data plane is connected and takes at most 30 s through a partition (see Rules, freshness). A control plane outage longer than the token lifetime stops new sign-ins and token refreshes; running sessions continue.

## Rules

- **Ordering.**
  - Config versions apply strictly in order per org. A gap or mismatched base gets `NEED_FULL_SNAPSHOT`, and the outbox then sends a full snapshot.
  - A new control plane epoch (after an RDS restore) is accepted only as a full snapshot, after the operator has resolved the `ConfigDiff`. Updates from an older epoch get `STALE_EPOCH`. Since the namespace API (2026-12) the control plane pushes changes and never a new epoch, so nothing is set aside any more; the `reconcile` operator command and the leftovers routes were removed on 2026-12-25.
  - Different orgs are independent.
- **Idempotency.**
  - Config by `(org, version)`.
  - Admin commands by `command_id`.
  - Feed records by `(source, incarnation, index, ordinal)` for transport; usage by `attempt_id` as its stable logical identity, so a replay or a migration can't bill the same call twice; session summaries by `session_version`.
  - Grants by `grant_id`; settlements are cumulative, so a repeated one changes nothing.
- **Feed membership lookup.** The control plane resolves the live org ids in a
  feed batch with one database query before processing its org records. A shard
  health report resolves its org population separately, so a failed monitoring
  lookup remains best-effort and cannot refuse the batch.
- **Durable feed custody.** Ingest bounds encoded bytes and record count,
  authenticates membership in one bulk query while holding placement locks,
  and stores accepted records and the source cursor in one transaction.
  Wrong-owner records retain their transport ordinal but enter no inbox or
  side-effect path. Lost acknowledgments enqueue no extra copy. Global and
  per-org durable capacity budgets bound pending payload bytes and row count;
  refusing custody leaves the data plane responsible for retry.
- **Independent processing.** Supervised workers use the background database
  pool in both development and production. Fenced leases and bounded attempts
  prevent an expired worker from completing a replacement worker's job. Core
  mutable resource/lease records retain accepted order within each session,
  including during backoff. Immutable Subagent creation can bypass a missing
  projection dependency; unrelated sessions keep progressing. A missing parent
  does not expire from accepted custody, and replay never resurrects a deleted
  child. Mutable resource/lease writes lock the CP session row through their
  transaction: a committed soft deletion is skipped, a missing projection
  retries, and a foreign owner never receives a mirror write. A write already
  holding the guard completes before deletion can commit; retained historical
  mirrors are not rewritten by later records. [Mutable projections](mutable-projections.md)
  add session-owned causal revisions and snapshot floors across delayed source
  histories. An authoritative reset can bypass an older mutable item in backoff,
  while ordinary resource/lease items retain their session order. External events
  retain order even if an earlier
  core transaction retries. Core workers take the organization placement lock
  before the lane lock. Return-to-v1 is retired with v1; a database trigger
  still rejects old CLI return writes while custody remains.
- **Channel schedule custody.** A shard's channel fire uses the protected feed
  endpoint for live delivery and replay, even when no session summary accompanies
  it. An older control plane cannot acknowledge an unknown occurrence. The channel
  delivery state requires protocol four before replication or image import and
  survives an otherwise empty session image. Fire custody shares the core
  transaction and session ownership fence: missing projections retry, while
  foreign and deleted sessions are skipped. See
  [schedule processing](../../../crates/server/src/domains/data_plane/schedules.rs)
  and its [regressions](../../../crates/server/src/domains/data_plane/tests/schedules.rs).
- **Monetary receipts.** A usage journal, cost posting, policy debits, feed
  cost, monitoring counters and core receipt commit or roll back together.
  Database failures are not duplicates. Restored incarnation replays preserve
  logical usage deduplication. Summary outcome counters use a separate
  `(org, session, full history branch, version)` receipt after protocol four
  (legacy summaries use branch zero): the producer's list version omits the
  branch's random low bits, so two restores within one second may reuse it.
  The complete opaque branch distinguishes those new outcomes, while transport
  source/incarnation changes cannot make a replay count again. An older version
  first delivered after a
  newer projection still counts once, while replay does not count again. The
  latest projection alone controls mutable CP session state. Existing legacy
  monitoring totals are not retroactively reconstructed by these receipts.
  A missing real session projection waits when scoped policies need it.
  Billable failures stay in custody with bounded error metadata and retry;
  they are never parked away or acknowledged as processed.
- **External receipts.** Listener delivery, warehouse export and spend-hold
  refresh happen after the core transaction. Separate listener/warehouse
  checkpoints stop a warehouse retry from rerunning completed listener pages.
  Event pointers are read one bounded page per attempt, with a durable next
  sequence; warehouse keys include the page's starting sequence. External
  systems still need their own idempotency keys: a crash after a remote effect
  and before its receipt can repeat that effect. Existing best-effort listener
  and task-webhook network failure behavior is unchanged; outbound work no
  longer escapes the bounded worker group through detached webhook tasks.
- **Historical pointer ownership.** A feed Ack does not release event history.
  A negotiated fleet-only event-page read can continue through a public session
  tombstone, with exact org ownership at both planes. Hosted deletion must
  retain the referenced immutable history until explicit erase or a separate
  completed-effects watermark permits reclamation. A missing child projection
  retries instead of being mistaken for an empty event range. Older fleets
  retain ordinary live-session event reads; discovery authentication and
  transport failures never downgrade to that fallback.
- **Who is the source of truth.**
  - The control plane owns config, secrets and policy.
  - The data plane owns sessions, files, placement and running usage counters.
  - For a connection whose `refresh_owner` is `DATA_PLANE`, the newest token arrives through the feed, and the control plane stores it without refreshing on its own.
  - The control plane owns budgets: its ledger and usage policies decide, and shards enforce locally from spend allowances it grants. The guarantee is a strict cap on authorized spend: grants are reserved when issued, shards reserve each operation's maximum cost before starting it, and money returns to the balance only through a closed settlement. A lost shard's open grants count as spent until disaster recovery reconciles them. If the control plane is down, shards run until their allowances are spent, then new turns wait.
  - Allowance decisions lock the org before reading its policy cap, then
    settle, compute exposure and save the idempotent grant in that same
    transaction. A concurrent feed-cost posting cannot make an old cap combine
    with newer exposure. The authenticated plane is checked against locked
    placement. Paused/exhausted policies retain a zero cap; the existing period
    reset runs before deciding whether a new window may spend. Disabled
    policies remain excluded. Period reset compares the exact observed policy
    snapshot; a changed row is reloaded without another reset, so stale checks
    cannot erase new-window debits or revive a concurrent operator edit.
    After rollover attempts, the cap uses one complete policy snapshot, so
    concurrent policy edits cannot combine incompatible allowing versions.
    Financial helper reads use the caller's transaction connection, including
    timezone and posting lookups, so concurrent grants cannot exhaust the pool
    while the lock holder waits for a second connection. Timezone read failure
    refuses the grant rather than selecting a different calendar boundary.
    Spend-hold HTTP refresh stays outside the grant
    transaction.
  - Feed core takes that same organization lock before its lane lock, so
    return and billing cannot straddle an uncommitted cap read. Logical
    summary receipts retain organization ownership independently of latest
    projection highwater. Protocol four includes the full opaque history branch
    in logical outcome identity, while current-fleet proof alone authorizes
    changing the latest summary branch. Restore/activation snapshots are
    projection-only and do not manufacture another outcome. The database return
    fence also protects older CLI writers.
  - Allowances carry the org's money only. A session's own budgets (its own, its agent's, its person's) are shared with other sessions, so the control plane checks them after each usage the feed brings, as a v1 worker checks between steps, and holds the session on its shard with the `spend-hold` session command when one stops or pauses it: the shard's gate then answers with that reading instead of a reservation. The call that crossed the line is not undone. The hold is released when a budget changes and re-checked in a bounded background task after the org's shard asks for an allowance, keeping shard HTTP calls off the grant response path ([spend_holds.rs](../../../crates/server/src/domains/data_plane/spend_holds.rs)).
  - A refreshed connection token carries a higher revision than the one it replaces; a lower revision (delayed feed, old snapshot) never overwrites it.
- **Delivery and retention.** A shard keeps feed records until they are acknowledged, also while draining; a shard is retired only after its feed is fully acknowledged. The feed also stays in the shipped log for 30 days, so a restored control plane can replay from its own cursor. Inbox processing is independent of that archive window; pending custody has no automatic expiry. A data-plane sender archives only the exact acknowledged prefix it sent, even if the control plane already has a later cursor after a lost Ack. Delivery and the archive have their own pace: batches go out every 200 ms, and what the control plane stored is archived together once a minute or at 1 MB (`AGENTD_FEED_ARCHIVE_SECS`, `crates/agentd/src/stream/feed_hold.rs`). The records stay in the shard's state until that archive is written, so a new leader sends them again and the control plane keeps the first; a replay archives what is held first. A batch with event pointers and a draining shard's feed are archived at once. An install's `/v1/stream` reads the archive and then what the shard's leader still holds (`crates/agentd/src/install/stream/tail.rs`), so its readers don't wait for the archive, and a reader that has caught up asks only the leader, not the object store.
- **Large minute populations.** A Health population remains one unchanged
  committed Raft record and primary feed position. Peers advertise
  `feed.health_parts` before exchanging its bounded, fixed-boundary parts;
  semantic binary digests survive JSON field-order changes and replica replay.
  The control plane durably stores each part and a small receipt before replying,
  then advances the primary cursor only after explicit whole-population
  finalization verifies every leaf and the root. Parts can drain independently,
  so a large population need not fit in a single request or backlog slot. A
  normal batch cannot pass an unfinished population. Empty populations finalize
  explicitly. Original records are retained on refusal; monitoring is never
  silently truncated or replaced with invented primary ordinals.
  The sender streams the unchanged original archive directly into bounded
  object-store multipart uploads before retiring the source. It uses no
  whole-population temporary file. Old control planes receive their original
  JSON shape as a conditional archive stream; a size refusal explicitly requires
  a CP upgrade and retains the source/archive. Public stream compatibility is
  owned by [testing](testing.md) and the replay implementation.
  Nested org ownership is fixed at durable acceptance under placement locks;
  later moves do not erase accepted historical population. The first logical
  report chosen at durable admission for a minute owns all its population parts;
  a later leader's report cannot win while an earlier body retries. A database
  owner marker fences legacy NULL header writers during a mixed-worker rollout;
  they retry until upgraded, while existing historical complete snapshots remain
  valid. A later report cannot mix a different population into the chosen one. Per-org receipts prevent
  duplicate fragments from incrementing population twice.
- **Freshness.** Suspension and policy changes are pushed at once. Every executor, stream node and egress proxy must have heard from the change stream within 30 s, or it stops starting new work; that bounds suspension through a partition.
- **Bounded reads.** No single read may hold a long session's history in memory, on either plane (2026-12-04: one events read of a 400 MB session ran a server pod out of memory). The `events` and `log` session reads stop at 1000 rows and about 4 MiB (one larger row comes back alone) and, asked with `paged=1`, answer `{events, more}` (`SessionEventPage` in [dataplane.rs](../../../crates/contracts/src/dataplane.rs)); readers continue after the last sequence while `more`. Reads that fold the whole log (`trace`, `cost`, `spend`) walk the shard a byte-bounded page at a time and keep only their narrow rows. On the control plane every events list is a byte-bounded page that says when it stopped (`has_more`, `X-Has-More`), forks read only messages and turn ends, and an export refuses a history over 64 MiB (`session_too_large_to_export`) rather than loading it.
  The data plane's subagent platform store walks those same shard pages. It retains at most 100 recent messages (ten by default) and folds turn outcome across pages; an idle wait resumes from its last read sequence instead of loading the full history on every poll.
- **Evolution.** Additive changes only within a route prefix (`/v1`, `/install/v1`): new fields, new tagged variants, new values, and readers ignore what they don't know. A breaking change means a new prefix, with both served during the switch. These are the same rules as the session protocol.
  `LinkCapabilities.features` names optional behavior. A missing discovery route
  means baseline support, so old peers continue serving existing config and
  feed traffic. Before pushing an `env` or `resolve` secret source, the control
  plane checks the data plane's advertised feature; otherwise it keeps that
  update in the retrying outbox until the data plane rolls forward. Ordinary
  stored-secret and agent updates do not need a discovery round trip. For
  `/v1/injected/{name}/mcp`, MCP `initialize` already negotiates protocol
  version and advertises optional methods in `capabilities.extensions`; clients
  use that response rather than assuming every injected server has every
  extension.
- **Security.**
  - mTLS between the planes.
  - Plaintext secrets never cross: the control plane seals them, and only executors unseal.
  - Data keys are wrapped with the data plane's KMS key, so a dump of the shard doesn't expose them. Until step 10 the wrapping key is a local key (`EVERRUNS_DP_KEY` on the control plane, `AGENTD_DP_KEY` on executors). Sealing is AES-256-GCM, and the associated data names the org, item and revision, so a sealed value can't be moved to another org or replayed as another revision.

## Data plane v1

v1 implements the same contract trivially. It shares RDS, so `ApplyConfig` is a no-op ack and the feed is empty. Its gateway is today's server, and the edge sends v1 orgs' session traffic there. Moving an org from v1 to v2 is: enable the org, send a full snapshot, import its sessions, then the edge starts routing the org to v2.

## Model providers

An org's model provider travels as a connection of kind `llm_provider` with id `llm:<provider key>` (the provider's normalized name, the key an agent's `model.provider` names). Its settings carry what a driver needs besides the key (provider type, base URL, chat API, request options); its token secret is the API key, sealed like any secret. The control plane syncs the whole set whenever the org's providers change and when the org is enabled, seals a key again only when it changed, and removes connections for providers the org no longer has. A provider with a personal sign-in (`chatgpt`) is not the org's to share and is never sent. Only the executor running a turn opens the key, for its session's own org, and keeps it in memory for 30 s. Types: `everruns_contracts::dataplane::LlmProviderSettings`; control plane `domains/data_plane/providers.rs`; shard `providers.rs`.

An organization can open its first chat before it has a model to name in the
agent declaration. When a message arrives, the shard reads the selected model
from that organization's published agent and stores it on the session before
admission. A send before model setup returns a configuration error locally.

A standalone install co-locates the gateway and its feed consumer. Authenticated
feature discovery has one route owner and includes only the consumer operations
that install implements. Multipart Health is advertised only with the shared
install archive. At most four whole requests are admitted before body
materialization; excess intake is refused, and parsing/validation uses the
shared read CPU lane with cancellation-safe permit ownership. Bounded parts
acknowledge transport progress, and finalization
verifies the exact immutable archive header, count and population digest before
advancing the primary position. No hosted inbox database is needed; the archive
is this consumer's durable state. A gateway started without an install store
does not advertise multipart support and retains oversized Health at source
until a shared archive is configured. Its node persists the feed archive before
committing source Ack,
so a consumer response alone cannot discard unarchived history. Public install
credentials and the private link token keep their separate authorization layers.
