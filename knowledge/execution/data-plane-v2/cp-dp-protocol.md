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

Status: approved 2026-11-09; implemented in plan step 7 (2026-11-11). Part of [design.md](design.md) (data plane v2). The wire types are `everruns_contracts::dataplane`, and sealing is `everruns_contracts::dataplane_seal`. The data plane side is `crates/agentd` (`gateway_dp.rs`, `node_control.rs`, `org_token.rs`), and `crates/agentd-testkit/src/fake_cp.rs` is a fake control plane for shard tests. The control plane side is the server's `domains/data_plane` (outbox, feed, allowances, org tokens) and the operator CLI `everruns-dataplane`.

## Shape

| Channel | Direction | Carries | Delivery |
| --- | --- | --- | --- |
| **Config** | control → data | Full agent definitions, tenant secrets and connections, tenant policy | Per-org versioned stream from an RDS outbox, retried until acknowledged |
| **Org admin** | control → data | Enable, suspend, resume, export, delete an org | Idempotent commands with a status to poll |
| **Feed** | data → control | Usage, session summaries, refreshed tokens, org events, health | Batched, at least once, deduplicated by cursor |
| **Keys** | data ← control | Public keys that verify org tokens | The data plane pulls JWKS and caches it |

**Transport:** HTTPS with JSON bodies, mTLS between the planes (until step 10, a bearer token per registered plane: encrypted operator-configured credentials on the control plane, `AGENTD_DP_TOKEN` on the data plane, checked on both sides; a control plane with no token configured refuses every `/dp/v1` call). The link token is accepted only in `Authorization: Bearer`; org-token headers and cookies cannot authenticate the link. This is the same stack as the public `/v1` API (axum, serde types, OpenAPI). Traffic is low volume (config on edits, feed batches about once a second), so nothing here needs streaming. Both sides serve an internal `/dp/v1` prefix that the edge router never exposes publicly.

A node started with `AGENTD_CONTROL_PLANE` refuses to start without
`AGENTD_DP_TOKEN`, `AGENTD_JWKS_URL`, and at least one nonempty
`AGENTD_DATA_PLANE` id. An edge also requires a data-plane id; an install
gateway requires its link token for outbound shard requests even when TLS
requires client certificates on its inbound API.
Standalone `serve` supplies its own internal token. Node-only `/shard/*`,
`/raft/*`, and `/metrics` routes require that token in `Authorization: Bearer`; the shard
nodes, gateways, executors, and inspector send it on fleet requests. `/health`
remains open. Hosted nodes still require a private network because the shard
routes share the gateway listener; moving them to a separate internal listener
is a further isolation step.

The control plane builds its link context once in API state, including the
parsed link settings and pooled HTTP client. Its `/dp/v1` requests and injected
calls share that context; an invalid link configuration remains unavailable
until the server restarts with corrected settings.

Each registered plane has its own wrapping key and link token. Operators set them
with `everruns-dataplane link-credentials <id>`, passing a JSON object with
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
Summary updates retain the existing row's organization. These checks do not make
postprocessing asynchronous.

**Session traffic is not part of this protocol.** Messages, SSE and webhooks go from the edge router straight to the data plane. If the control plane is down, running sessions continue; edits and new orgs wait until it is back.

**Placement is not part of this protocol either.** The control plane only says which data plane an org uses. Inside the data plane, any shard may host sessions of any org, and sessions move freely between shards (see "Placement" in [design.md](design.md)).

Allowance retries belong to the authenticated organization as well as their
opaque request identity. Reusing another organization's legacy global identity
refuses the transaction, including attempted settlements, without exposing its
grant.

## Endpoints

Served by the data plane, called by the control plane:

| Method and path | Body → reply | Notes |
| --- | --- | --- |
| `GET /dp/v1/capabilities` | → `LinkCapabilities` | Authenticated feature discovery. An older data plane answers 404; the control plane treats that as the baseline feature set. New secret source kinds are sent only after the data plane advertises them. |
| `PUT /dp/v1/orgs/{org}/config/{epoch}/{version}` | `ConfigUpdate` → `ConfigAck` | One call per tenant change set, in order; idempotent by `(org, epoch, version)` |
| `GET /dp/v1/orgs/{org}/config` | → `{ "epoch": u64, "applied_version": u64 }` | Resume the outbox after a restart, detect gaps |
| `POST /dp/v1/orgs/{org}/sessions` | `{ id, agent_ref }` → the session | The control plane's `POST /v1/platform/sessions` for a v2 org: it writes the session's record, delivers the agent, then creates the running session under the record's id at the agent's current revision. Idempotent by `id`; an agent the org does not have answers 404 |
| `POST /dp/v1/orgs/{org}/config/unknown` | `ConfigKnown` → `ConfigDiff` | After a control plane restore: the control plane sends the revisions it knows, and the data plane answers with the agent revisions, secrets and connections it holds beyond them. A POST because the known set can be larger than a query string |
| `GET /dp/v1/orgs/{org}/config/leftovers` | → `ConfigLeftovers` or null | What a new epoch's first full snapshot lacked, set aside (not served). `everruns-dataplane reconcile <org>` lists it |
| `POST /dp/v1/orgs/{org}/config/leftovers` | `ClearLeftovers` → `CommandAck` | Forget the leftovers, once the control plane wrote them back into its outbox (`--keep`) or chose to drop them (`--drop`) |
| `POST /dp/v1/feed/replay` | `FeedReplay` → `{ command_id, resent }` | Ask a shard to resend feed records from the shipped log (30 days) |
| `PUT /dp/v1/orgs/{org}` | `OrgEnable` → `CommandAck` | Enable the org on this data plane: data key, placement policy |
| `POST /dp/v1/orgs/{org}/state` | `{ command_id, state: "active" \| "suspended", reason }` → `CommandAck` | Suspension takes effect immediately |
| `POST /dp/v1/orgs/{org}/exports` | `{ command_id, export_id }` → `CommandAck` | Writes `orgs/{org}/exports/{export_id}.tar.zst` |
| `DELETE /dp/v1/orgs/{org}` | `{ command_id }` → `CommandAck` | Tombstone now; bytes removed by the explicit deletion job |
| `GET /dp/v1/orgs/{org}/commands/{command_id}` | → `CommandStatus` | Progress of long commands |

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
[gateway validation](../../../crates/agentd/src/gateway_storage_batch.rs).

Served by the control plane, called by the data plane:

| Method and path | Body → reply | Notes |
| --- | --- | --- |
| `GET /dp/v1/capabilities` | → `LinkCapabilities` | Authenticated feature discovery for future data-plane callers. An older control plane's 404 means baseline `/dp/v1`. |
| `POST /dp/v1/feed` | `FeedBatch` → `FeedAck` | At least once; deduplicated by `(source, incarnation, index, ordinal)` |
| `POST /dp/v1/tenants/{org}/allowances` | `AllowanceRequest` → `AllowanceGrant` | A shard asks for spend allowance when low and settles earlier grants; idempotent by `request_id` |
| `POST /v1/injected/{name}/mcp` (well-known, under the data plane's `AGENTD_CONTROL_PLANE`) | MCP JSON-RPC with a session token → MCP reply | What a session's tools ask the control plane at call time: its injected servers (`injected::CONTROLLER_SERVERS`: credentials, platform commands, the person's MCP servers, Memory files). The executor signs the token; it names the session's org and, from the session's own record, the person who sent the turn the call acts for. The control plane runs the v1 worker command behind each call (`domains/data_plane/calls.rs`). Org settings never cross this way: they come with the org's pushed config |
| `POST /dp/v1/connections/{id}/refresh-lease` | `{ holder, token_revision }` → `{ granted, expires_unix_ms }` | One refresher per connection token at a time (served by the data plane registry when `refresh_owner` is `DataPlane`; listed here for completeness) |
| `GET /.well-known/jwks.json` | → JWKS | Cached; refreshed on unknown `kid` |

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

## Org tokens

The edge router and gateways check a JWT signed by the control plane (EdDSA). The keys come from `/.well-known/jwks.json`, which the data plane fetches and caches. No call goes back to the control plane per request.

| Claim | Meaning |
| --- | --- |
| `sub` | user id or API key id |
| `org` | org id |
| `dp` | data plane id (the edge routes on this) |
| `scope` | roles and scopes (`sessions:write`, `admin`, ...) |
| `exp` | short: about 10 minutes |
| `jti` | token id, for audit |

A gateway requires org tokens when `AGENTD_JWKS_URL` is set. `sessions:write` lets a caller create sessions in its own org and drive them, and a session of another org answers as missing. `admin` is for operators and is never minted by the control plane. The gateway fetches the JWKS again on an unknown `kid`, at most every 10 s.

The browser and CLI need no token code: the edge exchanges the caller's own credential (console cookie, API key, or bearer token, with `X-Org-Id`) for an org token at the control plane's `POST /v1/platform/auth/token`, caches it by a hash of the credential, and fetches a fresh one halfway through a short life or a minute before expiry. "Not on a data plane" (409) is cached for a minute. The exchanged-token and unknown-session caches each keep at most 10,000 recently used entries. A caller may also send an org token itself (`X-Everruns-Org-Token`, the `everruns_org_token` cookie, or a bearer EdDSA JWT); the edge checks it and refuses an expired or forged one rather than falling back to another credential. **API keys** are long-lived, so exchanging them for a short token means revoking a user or key takes effect within the token lifetime. A suspended org is pushed through the org state endpoint, so suspension is immediate while the data plane is connected and takes at most 30 s through a partition (see Rules, freshness). A control plane outage longer than the token lifetime stops new sign-ins and token refreshes; running sessions continue.

## Rules

- **Ordering.**
  - Config versions apply strictly in order per org. A gap or mismatched base gets `NEED_FULL_SNAPSHOT`, and the outbox then sends a full snapshot.
  - A new control plane epoch (after an RDS restore) is accepted only as a full snapshot, after the operator has resolved the `ConfigDiff`. Updates from an older epoch get `STALE_EPOCH`. What that snapshot lacks (an agent at a newer revision, a secret or connection it does not name) is set aside as the org's leftovers rather than dropped, until `everruns-dataplane reconcile <org> --keep|--drop` resolves it.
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
- **A record that cannot be stored.** The acknowledgement stops before it, so the shard sends it again. One that is still failing after 10 attempts and longer than a subagent may wait for its parent (10 minutes) plus five minutes is parked: the control plane keeps its position, kind, session and error in `dp_feed_failures` and acknowledges past it. Otherwise a single bad record would hold up every later record on that shard's feed, including usage and summaries. If the failure can't be recorded either (the database is down), nothing is parked. Source: `crates/server/src/domains/data_plane/feed.rs` (`park`).
  - Every call can be retried safely.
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
  - Allowances carry the org's money only. A session's own budgets (its own, its agent's, its person's) are shared with other sessions, so the control plane checks them after each usage the feed brings, as a v1 worker checks between steps, and holds the session on its shard with the `spend-hold` session command when one stops or pauses it: the shard's gate then answers with that reading instead of a reservation. The call that crossed the line is not undone. The hold is released when a budget changes and re-checked in a bounded background task after the org's shard asks for an allowance, keeping shard HTTP calls off the grant response path ([spend_holds.rs](../../../crates/server/src/domains/data_plane/spend_holds.rs)).
  - A refreshed connection token carries a higher revision than the one it replaces; a lower revision (delayed feed, old snapshot) never overwrites it.
- **Delivery and retention.** A shard keeps feed records until they are acknowledged, also while draining; a shard is retired only after its feed is fully acknowledged. The feed also stays in the shipped log for 30 days, so a restored control plane can replay from its own cursor.
- **Freshness.** Suspension and policy changes are pushed at once. Every executor, stream node and egress proxy must have heard from the change stream within 30 s, or it stops starting new work; that bounds suspension through a partition.
- **Bounded reads.** No single read may hold a long session's history in memory, on either plane (2026-12-04: one events read of a 400 MB session ran a server pod out of memory). The `events` and `log` session reads stop at 1000 rows and about 4 MiB (one larger row comes back alone) and, asked with `paged=1`, answer `{events, more}` (`SessionEventPage` in [dataplane.rs](../../../crates/contracts/src/dataplane.rs)); readers continue after the last sequence while `more`. Reads that fold the whole log (`trace`, `cost`, `spend`) walk the shard a byte-bounded page at a time and keep only their narrow rows. On the control plane every events list is a byte-bounded page that says when it stopped (`has_more`, `X-Has-More`), forks read only messages and turn ends, and an export refuses a history over 64 MiB (`session_too_large_to_export`) rather than loading it.
  The data plane's subagent platform store walks those same shard pages. It retains at most 100 recent messages (ten by default) and folds turn outcome across pages; an idle wait resumes from its last read sequence instead of loading the full history on every poll.
- **Evolution.** Additive changes only within `/dp/v1`: new fields, new tagged variants, new values, and readers ignore what they don't know. A breaking change means `/dp/v2`, with both served during the switch. These are the same rules as the session protocol.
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
