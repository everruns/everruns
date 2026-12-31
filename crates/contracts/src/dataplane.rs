//! The types a cluster's nodes and its install exchange, and the records a
//! controller reads from the install's `/v1/stream`.
//!
//! A node delivers its feed, Health and spend questions to the install it
//! runs under (`node --install`), on the cluster-internal routes below. No
//! controller serves or calls these routes: a controller such as the
//! Everruns server reads the public `/v1/stream` and drives the public
//! namespace API. The types live here, in a crate both sides already depend
//! on, so a controller never pulls in agentd's storage.
//!
//! Decisions:
//! - Readers ignore what they don't know: serde's default for fields, a
//!   config change of an unknown kind is skipped rather than refused, and a
//!   feed record of an unknown type reads as [`Record::Unknown`]. The
//!   routes evolve additively; a breaking change is a new prefix.
//! - Byte fields (sealed secrets, wrapped keys) are base64 strings, so the
//!   JSON stays readable and the types need no extra serde helpers.
//! - Policy fields the data plane only passes on (limits, egress) stay JSON
//!   values: their shapes are owned by the features that enforce them.
//! - A connection's kind is `connection_kind` on the wire, because a config
//!   change is tagged by `kind` and the two would collide.
//! - One addition to the approved shapes, additive: an allowance grant may
//!   say the most one provider call may cost (`per_call_micros`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The prefix of the routes a node calls on its install. Cluster-internal:
/// behind the fleet token, never exposed by the edge router.
///
/// Decision: named for who serves it. These were the `/dp/v1` routes a
/// control plane once served; since controllers read `/v1/stream` only the
/// install answers them, and every node delivers to its own install.
pub const PREFIX: &str = "/install/v1";
/// Feature discovery: which of the features below the install speaks.
pub const CAPABILITIES_PATH: &str = "/install/v1/capabilities";
/// `POST`: a [`FeedBatch`], answered with a [`FeedAck`].
pub const FEED_PATH: &str = "/install/v1/feed";
/// `POST`: one [`FeedHealthPart`].
pub const FEED_HEALTH_PATH: &str = "/install/v1/feed/health";
/// `POST` on a node: a [`FeedReplay`] (resend archived feed).
pub const FEED_REPLAY_PATH: &str = "/install/v1/feed/replay";
/// `POST`: an [`AllowanceRequest`] for one tenant (route pattern).
pub const ALLOWANCES_ROUTE: &str = "/install/v1/tenants/{tenant}/allowances";

/// [`ALLOWANCES_ROUTE`] for `tenant`.
pub fn allowances_path(tenant: &str) -> String {
    format!("/install/v1/tenants/{tenant}/allowances")
}

/// Content-addressed immutable history manifest; authority also includes the
/// original source, incarnation, feed index/ordinal, org, session and branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedEventCustody {
    pub manifest_sha256: String,
}

/// Causal authority copied with one logical session, independent of shard indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutableStamp {
    pub history_branch: u64,
    pub generation: u64,
    pub revision: u64,
}

/// A current registered fleet attests this exact session view before the CP
/// switches its mutable branch epoch. Branch numbers are compared by equality.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutableAuthority {
    pub session: crate::typed_id::SessionId,
    pub org: String,
    pub incarnation: u64,
    pub generation: u64,
    pub history_branch: u64,
    pub revision: u64,
    pub pending: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutableRecoveryStep {
    pub authority: MutableAuthority,
    pub request: crate::typed_id::EventId,
    pub activate: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutableRecoveryCall {
    pub expires_unix_ms: i64,
    pub step: Option<MutableRecoveryStep>,
}
pub const MUTABLE_RECONCILE_PATH: &str = "/install/v1/feed/mutable/reconcile";

/// Optional features discovered over the authenticated [`CAPABILITIES_PATH`].
/// A peer without the endpoint has the baseline contract.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkCapabilities {
    #[serde(default)]
    pub features: BTreeSet<String>,
}

pub const SECRET_SOURCE_ENV: &str = "secret_source.env";
pub const SECRET_SOURCE_RESOLVE: &str = "secret_source.resolve";
pub const FEED_REPLAY: &str = "feed.replay";
/// Private bounded event reads keep feed custody after public session deletion.
pub const FEED_EVENTS: &str = "feed.events";
/// Immutable event-range escrow bound to the original feed position.
pub const FEED_EVENT_ESCROW: &str = "feed.event_escrow";
pub const FEED_MUTABLE: &str = "feed.mutable_stamps";
pub const FEED_MUTABLE_RECOVERY: &str = "feed.mutable_recovery";
pub const FEED_MUTABLE_PATH: &str = "/install/v1/feed/mutable";
pub const FEED_INGEST: &str = "feed.ingest";
/// Bounded multipart custody of one unchanged Health primary record.
pub const FEED_HEALTH_PARTS: &str = "feed.health_parts";
pub const FEED_HEALTH_MAX_BYTES: usize = 8 << 20;
pub const FEED_HEALTH_MAX_PARTS: u32 = 65_536;
/// Maximum encoded feed request and records accepted in one custody transaction.
pub const FEED_INGEST_MAX_BYTES: usize = 4 << 20;
pub const FEED_INGEST_MAX_RECORDS: usize = 4096;

pub const SPEND_ALLOWANCES: &str = "spend.allowances";
pub const INJECTED_RUNTIME_SERVICES: &str = "runtime.injected_services";

pub const SESSION_STORAGE_BATCH: &str = "session.storage_batch";

impl LinkCapabilities {
    pub fn supports(&self, feature: &str) -> bool {
        self.features.contains(feature)
    }

    pub fn data_plane() -> Self {
        Self {
            features: [
                SECRET_SOURCE_ENV,
                SECRET_SOURCE_RESOLVE,
                FEED_REPLAY,
                FEED_EVENTS,
                FEED_EVENT_ESCROW,
                SESSION_STORAGE_BATCH,
                FEED_MUTABLE_RECOVERY,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }

    pub fn control_plane() -> Self {
        Self {
            features: [
                FEED_INGEST,
                FEED_HEALTH_PARTS,
                FEED_MUTABLE,
                FEED_MUTABLE_RECOVERY,
                SPEND_ALLOWANCES,
                FEED_EVENT_ESCROW,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }
}

// ---------------------------------------------------------------- config

/// One tenant change set, as an install applies a namespace push
/// (`/v1/namespaces/{ns}/...`) in-process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigUpdate {
    /// The control plane's epoch; a restored control plane starts a new one.
    pub epoch: u64,
    /// Monotonic per org within an epoch, assigned by the outbox.
    pub version: u64,
    /// 0: a full snapshot; otherwise must equal the applied version.
    pub base_version: u64,
    /// Each change as sent; read with [`ConfigChange::parse`], so a change
    /// of a kind the reader doesn't know is skipped, not refused.
    pub changes: Vec<Value>,
}

impl ConfigUpdate {
    /// New source kinds cannot be silently skipped by an older data plane.
    /// Existing stored secrets and other config changes need no handshake.
    pub fn required_features(&self) -> serde_json::Result<BTreeSet<&'static str>> {
        let mut required = BTreeSet::new();
        for change in &self.changes {
            if change.get("kind").and_then(Value::as_str) == Some("RuntimePolicy") {
                let _: ConfigChange = serde_json::from_value(change.clone())?;
                required.insert(INJECTED_RUNTIME_SERVICES);
                continue;
            }
            if change.get("kind").and_then(Value::as_str) != Some("Secret") {
                continue;
            }
            // A malformed known secret must not be silently skipped while
            // deciding whether the destination can decode it.
            let secret: SealedSecret = serde_json::from_value(change.clone())?;
            match secret.source {
                SecretSource::Stored => {}
                SecretSource::Env => {
                    required.insert(SECRET_SOURCE_ENV);
                }
                SecretSource::Resolve => {
                    required.insert(SECRET_SOURCE_RESOLVE);
                }
            }
        }
        Ok(required)
    }
}

/// One change in a [`ConfigUpdate`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind")]
pub enum ConfigChange {
    /// A new revision of one agent.
    Agent(AgentDefinition),
    /// A new revision of one tenant secret, sealed under the org's data key.
    Secret(SealedSecret),
    /// A connection and the secret holding its token.
    Connection(Connection),
    /// The tenant's policy, whole.
    Policy(TenantPolicy),
    /// Typed runtime policy; emitted only to a negotiated protocol-5 fleet.
    #[cfg(feature = "runtime")]
    RuntimePolicy(crate::runtime::runtime_policy::RuntimePolicy),
    /// `of` is `agent`, `secret` or `connection`. Running turns keep the
    /// revision they started with.
    Removal { of: String, id: String },
}

impl ConfigChange {
    /// `None`: a kind this reader does not know.
    pub fn parse(change: &Value) -> Option<Self> {
        serde_json::from_value(change.clone()).ok()
    }

    /// The change as it goes on the wire.
    pub fn to_value(&self) -> Value {
        // A derived Serialize of plain data cannot fail.
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// A fully resolved agent: everything a turn needs, and no platform id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentDefinition {
    /// The control plane's opaque agent key.
    pub agent_id: String,
    /// Monotonic per agent.
    pub revision: u64,
    /// The package format version.
    #[serde(default = "one")]
    pub format: u32,
    /// The agent package manifest. Secrets only as [`SealedSecret`] ids.
    pub package: Value,
    /// The host's own names for this agent, when this key is an agent on
    /// its own harness (data plane v2 parity gap 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<AgentCard>,
}

/// What a tool that picks another agent by the host's id (coordination,
/// handoff, teams) finds on the data plane: the org's agent catalog, one
/// card per agent, pushed with the agent's own key.
///
/// Decision: the Engine stays id-free. Its declarations name things, and a
/// card is never what a session runs: a session runs `package`. A card
/// maps the host's ids, which those tools carry in their configuration, to
/// the key a child runs, and answers their reads of the agent and its
/// harness. MCP credentials in a card are redacted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentCard {
    /// The host's agent id.
    pub agent_id: String,
    /// The host's id of the harness the agent runs on.
    pub harness_id: String,
    /// The host's agent definition, as the runtime's `AgentDefinition`.
    pub agent: Value,
    /// Its harness, inheritance resolved, as the runtime's `HarnessDefinition`.
    pub harness: Value,
    /// The model preset the agent takes its models from, when it has one:
    /// the preset a `job` helper target looks in first
    /// (`runtime::helper_models::resolve_helper_model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_preset: Option<String>,
}

fn one() -> u32 {
    1
}

/// A tenant secret: AES-256-GCM under the org's data key. Shards store the
/// ciphertext only; executors unseal it in memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SealedSecret {
    pub secret_id: String,
    /// Monotonic per secret; a lower revision never overwrites a higher one.
    pub revision: u64,
    /// Base64.
    pub ciphertext: String,
    /// Base64, 12 bytes.
    pub nonce: String,
    pub data_key_id: String,
    /// How the executor obtains the value after opening the ciphertext.
    /// Older sealed secrets are stored values, regardless of their bytes.
    #[serde(default, skip_serializing_if = "SecretSource::is_stored")]
    pub source: SecretSource,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretSource {
    #[default]
    Stored,
    Env,
    Resolve,
}

impl SecretSource {
    pub fn is_stored(&self) -> bool {
        *self == Self::Stored
    }
}

/// Who refreshes a connection's token.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum RefreshOwner {
    /// The data plane refreshes and sends the new token on the feed.
    DataPlane,
    #[default]
    ControlPlane,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Connection {
    pub connection_id: String,
    /// `mcp_oauth`, `github`, `slack`, ... On the wire `connection_kind`:
    /// a config change's own tag is `kind`.
    #[serde(rename = "connection_kind")]
    pub kind: String,
    #[serde(default)]
    pub settings: Value,
    pub token_secret_id: String,
    #[serde(default)]
    pub refresh_owner: RefreshOwner,
}

/// The connection kind of an org's model provider.
pub const LLM_PROVIDER: &str = "llm_provider";

/// The connection kind of an MCP server's OAuth grant: its token secret is
/// an OAuth token set the data plane refreshes (`RefreshOwner::DataPlane`).
/// Its id starts with this kind, so an agent's server names it by
/// `oauth_provider_id`.
pub const MCP_OAUTH: &str = "mcp_oauth";

/// The connection kind of an org setting a data plane's tools read as they
/// run (data plane v2 parity): its `settings` are the value, it has no
/// token. Pushed whole whenever the setting changes, so a tool reads it
/// from the org's config rather than asking the control plane, and it
/// still reads it while the control plane is down.
pub const ORG_SETTING: &str = "org_setting";
/// The org's web search defaults and search accounts, without keys
/// (`runtime::web_search::WebSearchOrgSettings`).
pub const WEB_SEARCH_SETTING: &str = "setting:web_search";
/// The org's tool approval policy
/// (`tool_approval_policy::OrgToolApprovalPolicy`).
pub const TOOL_APPROVAL_SETTING: &str = "setting:tool_approval";
/// The egress grants the boundary enforces for the org: `{"patterns":
/// [...], "open": bool}`, patterns only when granted.
pub const EGRESS_SETTING: &str = "setting:egress";
/// The own tool approval settings (`tool_approval_policy::PersonalToolApproval`)
/// of the org member `user` (the control plane's user id), for the sessions
/// that person owns.
pub fn personal_approval_setting(user: &str) -> String {
    format!("setting:tool_approval_personal:{user}")
}
/// The org's helper model catalog (`runtime::helper_models::HelperCatalog`):
/// what a spawn's helper key resolves against on a shard.
pub const HELPER_MODEL_SETTING: &str = "setting:helper_models";

/// The secret holding the key of the org's search account `account` (an
/// organization connection whose provider has a search driver).
pub fn web_search_key_secret(account: uuid::Uuid) -> String {
    format!("web-search-key:{account}")
}

/// The secret holding the value of the MCP header placeholder `binding`
/// (`${BINDING}`) in an org's agent definitions.
pub fn mcp_binding_secret(binding: &str) -> String {
    format!("mcp:{binding}")
}

/// The secret holding the provider key a session's managed sandbox
/// credential names: the provider, and the exact owner the control plane
/// pinned at create (an identity, and for an organization account its
/// connection). Ids, not secrets, so the name says whose key it is.
pub fn sandbox_key_secret(
    provider: &str,
    actor_id: Option<uuid::Uuid>,
    connection_id: Option<uuid::Uuid>,
) -> String {
    let id = |id: Option<uuid::Uuid>| id.map_or_else(|| "-".to_owned(), |id| id.to_string());
    format!("sandbox:{provider}:{}:{}", id(actor_id), id(connection_id))
}

/// The connection id of the model provider an agent's `model.provider`
/// names (`key`, normalized as provider keys are).
pub fn llm_provider_connection(key: &str) -> String {
    format!(
        "llm:{}",
        crate::runtime_provider::ProviderKey::new(key).as_str()
    )
}

/// An [`LLM_PROVIDER`] connection's settings: what a driver needs besides
/// the API key, which is the connection's token secret.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LlmProviderSettings {
    /// The provider's key: its normalized name.
    pub provider_key: String,
    /// The driver: `openai`, `openrouter`, `anthropic`, ...
    pub provider_type: String,
    #[serde(default)]
    pub base_url: Option<String>,
    /// The chat API, when the provider selects one.
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub request_options: crate::provider::ProviderRequestOptions,
}

/// The org, seen by the data plane only as a tenant.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TenantPolicy {
    /// Safety nets only: per-shard caps, file quotas.
    #[serde(default)]
    pub limits: Value,
    /// Allowlists, caps, kill switch.
    #[serde(default)]
    pub egress: Value,
    #[serde(default)]
    pub placement: PlacementPolicy,
    /// Enabled feature stages.
    #[serde(default)]
    pub features: Vec<String>,
    /// The session event types the control plane wants copied onto the
    /// feed as `Record::Event`, for observers, trace exports and the
    /// warehouse export; `*` is every type. Empty: none, and left out of
    /// the change so an org that taps nothing keeps the policy it had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum PlacementPolicy {
    #[default]
    Shared,
    Dedicated {
        pool: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "result")]
pub enum ConfigAck {
    Ok {
        applied_version: u64,
    },
    AlreadyApplied {
        applied_version: u64,
    },
    /// A gap or a mismatched base: send a full snapshot.
    NeedFullSnapshot {
        applied_version: u64,
    },
    /// From an older control plane epoch: refused.
    StaleEpoch {
        epoch: u64,
    },
}

/// Where an org's applied config stands (in-process admin state).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigPosition {
    pub epoch: u64,
    pub applied_version: u64,
}

/// `POST /v1/namespaces/{ns}/config/unknown`: after a control plane
/// restore, what the data plane holds that the restored epoch doesn't know.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigDiff {
    /// `(agent_id, revision)`.
    pub agents: Vec<(String, u64)>,
    /// `(secret_id, revision)`.
    pub secrets: Vec<(String, u64)>,
    pub connections: Vec<String>,
}

/// What the control plane says it knows, for [`ConfigDiff`]: the newest
/// revision of each entry in its own epoch.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigKnown {
    pub agents: Vec<(String, u64)>,
    pub secrets: Vec<(String, u64)>,
    pub connections: Vec<String>,
}

/// What the data plane held
/// that a restored control plane's first full snapshot (epoch `epoch`)
/// lacked or held at an older revision. Set aside, not served, until an
/// operator keeps it (the control plane sends it again as config) or
/// drops it ([`ClearLeftovers`]). Running turns finish either way.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ConfigLeftovers {
    pub epoch: u64,
    pub agents: Vec<AgentDefinition>,
    pub secrets: Vec<SealedSecret>,
    pub connections: Vec<Connection>,
}

impl ConfigLeftovers {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.secrets.is_empty() && self.connections.is_empty()
    }
}

/// Forget the leftovers (in-process admin command).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClearLeftovers {
    pub command_id: String,
}

// ------------------------------------------------------------- org admin

/// Enable the org on this data plane (`PUT /v1/namespaces/{ns}` with a key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrgEnable {
    pub command_id: String,
    /// Base64: the org's data key, wrapped with the data plane's key.
    pub wrapped_data_key: String,
    pub data_key_id: String,
    #[serde(default)]
    pub policy: TenantPolicy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrgState {
    Active,
    Suspended,
}

/// Suspend or resume an org (`PUT /v1/namespaces/{ns}` with `open`).
/// Takes effect at once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgStateCommand {
    pub command_id: String,
    pub state: OrgState,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Export an org's data to the store (in-process admin command).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgExport {
    pub command_id: String,
    pub export_id: String,
}

/// `DELETE /v1/namespaces/{ns}`: a tombstone now; the bytes go with the
/// explicit deletion job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgDelete {
    pub command_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandAck {
    pub command_id: String,
    pub accepted: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Progress of a long admin command.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommandStatus {
    pub command_id: String,
    /// `running`, `done` or `failed`.
    pub state: String,
    #[serde(default)]
    pub progress: Option<f32>,
    #[serde(default)]
    pub error: Option<String>,
}

// ------------------------------------------------------------ allowances

/// `POST` [`ALLOWANCES_ROUTE`]. Idempotent by `request_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AllowanceRequest {
    pub request_id: String,
    pub shard: String,
    pub incarnation: u64,
    pub want_micros: i64,
    /// Usage against earlier grants since the last request.
    #[serde(default)]
    pub settlements: Vec<GrantSettlement>,
}

/// Cumulative, so a repeated or late settlement changes nothing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrantSettlement {
    pub grant_id: String,
    /// Cumulative actual cost charged to the grant.
    pub used_micros: i64,
    /// Still reserved by operations in flight.
    pub reserved_micros: i64,
    /// Final: nothing more will be charged; the rest returns to the balance.
    pub closed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllowanceGrant {
    /// Reserved in the ledger when issued.
    pub grant_id: String,
    /// 0: budget exhausted, or a policy stops spending.
    pub granted_micros: i64,
    /// After this the shard stops spending from the grant. The money is
    /// released only by a closed settlement, never by time.
    pub spend_until_unix_ms: i64,
    /// `budget_exhausted`, `ask_to_continue`, `suspended`.
    #[serde(default)]
    pub reason: Option<String>,
    /// The most one provider call may reserve; the shard's default when
    /// absent.
    #[serde(default)]
    pub per_call_micros: Option<i64>,
}

// ------------------------------------------------------------------ feed

/// `POST` [`FEED_PATH`]. At least once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedBatch {
    pub data_plane: String,
    /// The shard that produced the records.
    pub source: String,
    /// Bumped when the shard is rebuilt from a restore.
    pub incarnation: u64,
    /// Ordered by `(index, ordinal)`.
    pub records: Vec<FeedRecord>,
}

/// Deduplicated by `(source, incarnation, index, ordinal)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedRecord {
    /// Raft index of the entry that produced the record.
    pub index: u64,
    /// Its position among that entry's records.
    pub ordinal: u32,
    pub org_id: String,
    /// When the thing the record reports happened; the control plane's
    /// feed lag is measured from it.
    pub at_unix_ms: i64,
    /// The labels of the session the record is about, as it was created
    /// with them (agentd's stream filters on them); empty for records about
    /// no session, and for sessions created without labels.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, String>,
    #[serde(flatten)]
    pub record: Record,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum Record {
    /// One provider call attempt; a retry that bills again is a new one.
    Usage {
        session_id: String,
        turn_id: String,
        /// Usage's logical identity: a replay can't bill twice.
        attempt_id: String,
        /// The process died before usage came back; the reservation stays.
        #[serde(default)]
        unresolved: bool,
        agent_id: String,
        #[serde(default)]
        agent_hash: String,
        provider: String,
        model: String,
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: u64,
        cost_micros: i64,
        /// `model`, `tool`, `sandbox`, `egress`.
        kind: String,
    },
    /// A session's summary, for lists and search.
    Session {
        session_id: String,
        /// Monotonic within a history branch, also across normal moves.
        /// Legacy bodies compare this numeric version without an opaque epoch.
        session_version: u64,
        /// Full opaque history branch for logical outcome deduplication. The
        /// legacy list version deliberately omits its random low half.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history_branch: Option<u64>,
        /// Restore/activation refreshes state without reporting another outcome.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        projection_only: bool,
        agent_id: String,
        #[serde(default)]
        title: String,
        /// `idle`, `running`, `waiting`, `failed`, `deleted`.
        status: String,
        created_unix_ms: i64,
        last_activity_unix_ms: i64,
        turns: u64,
        #[serde(default)]
        cost_micros: i64,
        /// How the last turn ended: `completed`, `failed` or `cancelled`;
        /// empty before the first.
        #[serde(default)]
        last_turn: String,
    },
    /// A data-plane-refreshed connection token.
    SecretRefreshed {
        secret_id: String,
        revision: u64,
        ciphertext: String,
        nonce: String,
        data_key_id: String,
    },
    ConfigApplied {
        version: u64,
    },
    /// A session event the org's policy asks for (`TenantPolicy::events`),
    /// in the session's stream form (type, sequence, data, context). Feed
    /// positions make it arrive once.
    Event {
        session_id: String,
        event: Value,
    },
    /// A session's committed events in `from..=to` include some of the
    /// types its org's policy asks for (`types`): the control plane reads
    /// them from the session's history on its shard. Decision (2026-11-25):
    /// a pointer rather than a copy ([`Record::Event`], kept for records
    /// written before), so tapped events no longer sit in every replica's
    /// feed state until the control plane drains it.
    Events {
        session_id: String,
        from: i32,
        to: i32,
        types: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history_branch: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custody: Option<FeedEventCustody>,
    },
    /// One of a session's tasks reached a state its webhooks name
    /// (parity, Phase B): a terminal state (always, for the org's task
    /// webhooks), or waiting for input or an outbound message when one of
    /// the task's push configs asks for it. The control plane delivers it,
    /// once per feed position, as it does a v1 task's.
    TaskTransition {
        session_id: String,
        /// `terminal`, `awaiting_input` or `message`: the push configs'
        /// `event_filter` member.
        transition: String,
        /// The task in the webhook payload's form: `id`, `display_name`,
        /// `kind`, `state`, `session_id`, `summary`, `result_path`.
        task: Value,
        /// The task's push configs (made through the API or given at
        /// spawn) that ask for this transition.
        #[serde(default)]
        targets: Vec<PushTarget>,
    },
    /// One of a session's resources (a fleet sandbox, an activated skill)
    /// as its shard now holds it, or its removal (`resource: null`). The
    /// shard keeps them; the control plane mirrors them for the console's
    /// Resources panel.
    MutableReset {
        session_id: String,
        stamp: MutableStamp,
    },
    SessionResource {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stamp: Option<MutableStamp>,
        resource_id: String,
        /// The entry (`SessionResourceEntry`), or null once removed.
        #[serde(default)]
        resource: Value,
    },
    /// The lease of something one of a session's tools started at a
    /// provider (`LeasedResource`), as its shard now holds it. The control
    /// plane mirrors it so its sweeper stops what a session left running.
    Lease {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stamp: Option<MutableStamp>,
        lease: Value,
    },
    /// A subagent a session started on the data plane: the control plane
    /// gives it a session record under the same id, as a v1 subagent has.
    Subagent {
        session_id: String,
        origin: SubagentOrigin,
    },
    /// A schedule of a session whose replies go to a channel conversation
    /// fell due: the shard advanced the schedule and charged the run to it,
    /// and the control plane admits the message through the channel host
    /// under `message_id`, so the turn's replies are posted where the
    /// session is bound (`channel_delivery` on the session's platform
    /// state). Decision (2026-12-09): a shard that admitted the fire itself
    /// ran a turn nobody posted; only the control plane holds the channel.
    ScheduleFire {
        session_id: String,
        schedule_id: String,
        message_id: String,
        text: String,
        /// The input's metadata (`source`, `schedule_id`, its origin).
        #[serde(default)]
        metadata: Value,
    },
    OrgEvent {
        /// `budget_exhausted`, `limit_hit`, `suspended`.
        kind: String,
        #[serde(default)]
        detail: String,
    },
    /// A shard's minute report for Monitoring (`org_id` empty): its
    /// population from replicated state, and what its leader measured on
    /// the nodes. One per shard per minute; the control plane keeps the
    /// first it stores for a `(source, minute)` (a new leader may send the
    /// minute again).
    Health {
        sessions: u32,
        running_turns: u32,
        lag_ms: u32,
        /// Start of the minute reported, UTC milliseconds.
        #[serde(default)]
        minute_unix_ms: i64,
        /// Messages waiting for a turn.
        #[serde(default)]
        queued: u32,
        /// Turns running on a second or later attempt.
        #[serde(default)]
        resumed_turns: u32,
        /// Sessions this shard has handed to another shard, ever.
        #[serde(default)]
        forwarded: u64,
        /// Raft term: a change between minutes is a leader election.
        #[serde(default)]
        term: u64,
        #[serde(default)]
        leader: String,
        /// Members, and how many answered the leader this minute.
        #[serde(default)]
        nodes: u32,
        #[serde(default)]
        nodes_answering: u32,
        /// The fullest node's resident memory and its limit (0: unknown).
        #[serde(default)]
        rss_peak_bytes: u64,
        #[serde(default)]
        memory_limit_bytes: u64,
        /// The busiest node's CPU, in cores, and its limit (0: unknown).
        #[serde(default)]
        cpu_peak_cores: f32,
        #[serde(default)]
        cpu_limit_cores: f32,
        /// Worst node's one-minute p99s.
        #[serde(default)]
        admit_p99_ms: u32,
        #[serde(default)]
        ship_lag_p99_ms: u32,
        /// Population per tenant.
        #[serde(default)]
        orgs: Vec<OrgHealth>,
    },
    /// A record of a type this reader does not know.
    #[serde(other)]
    Unknown,
}

impl Record {
    /// The session the record is about, if it is about one.
    pub fn session_id(&self) -> Option<&str> {
        match self {
            Record::Usage { session_id, .. }
            | Record::Session { session_id, .. }
            | Record::Event { session_id, .. }
            | Record::Events { session_id, .. }
            | Record::TaskTransition { session_id, .. }
            | Record::MutableReset { session_id, .. }
            | Record::SessionResource { session_id, .. }
            | Record::Lease { session_id, .. }
            | Record::Subagent { session_id, .. }
            | Record::ScheduleFire { session_id, .. } => Some(session_id),
            _ => None,
        }
    }

    /// A reader must use the feature-specific endpoint, never legacy Unknown Ack.
    pub fn needs_mutable_endpoint(&self) -> bool {
        matches!(
            self,
            Self::MutableReset { .. }
                | Self::ScheduleFire { .. }
                | Self::Session {
                    history_branch: Some(_),
                    ..
                }
                | Self::Session {
                    projection_only: true,
                    ..
                }
                | Self::SessionResource { stamp: Some(_), .. }
                | Self::Lease { stamp: Some(_), .. }
        )
    }

    /// The record's type as it goes on the wire (`type`).
    pub fn kind(&self) -> &'static str {
        match self {
            Record::Usage { .. } => "Usage",
            Record::Session { .. } => "Session",
            Record::SecretRefreshed { .. } => "SecretRefreshed",
            Record::ConfigApplied { .. } => "ConfigApplied",
            Record::Event { .. } => "Event",
            Record::Events { .. } => "Events",
            Record::TaskTransition { .. } => "TaskTransition",
            Record::MutableReset { .. } => "MutableReset",
            Record::SessionResource { .. } => "SessionResource",
            Record::Lease { .. } => "Lease",
            Record::Subagent { .. } => "Subagent",
            Record::ScheduleFire { .. } => "ScheduleFire",
            Record::OrgEvent { .. } => "OrgEvent",
            Record::Health { .. } => "Health",
            Record::Unknown => "Unknown",
        }
    }
}

/// Where a subagent came from ([`Record::Subagent`]): the session that
/// started it and what it runs. Ids are the control plane's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentOrigin {
    /// The session that started it: its parent, or for a detached peer the
    /// session it was spawned from (its lineage, `forked_from_session_id`).
    pub parent_session_id: String,
    /// A detached peer (`spawn_agents` with `lifetime: detached`): no
    /// parent, its spend still counted against the spawner's root.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    pub harness_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// The parent's own ancestors, nearest first (empty when the parent is a
    /// root). With `parent_session_id` it is the child's whole lineage, which
    /// its shard cannot read from the parent's: depth and descendant caps
    /// need it. `None` on a child created before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_ancestors: Option<Vec<String>>,
}

/// Where a task's webhook goes ([`Record::TaskTransition`]).
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushTarget {
    /// The config's id, or `spec` for one given at spawn; for logs only.
    pub label: String,
    pub url: String,
    /// The HMAC-SHA256 signing key, when one given at spawn has one (the
    /// agent's own tool input, already in the session's log).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// The signing key of a config made through the API, sealed with the
    /// org's data key under [`dataplane_seal::push_secret_id`] by the edge
    /// that took it, so the shard and the feed hold ciphertext only; the
    /// control plane opens it to sign.
    ///
    /// [`dataplane_seal::push_secret_id`]: crate::dataplane_seal::push_secret_id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<SealedSecret>,
}

impl std::fmt::Debug for PushTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushTarget")
            .field("label", &self.label)
            .field("url", &self.url)
            .field("secret", &self.secret.as_ref().map(|_| "[redacted]"))
            .field("sealed", &self.sealed.is_some())
            .finish()
    }
}

/// One tenant's population in a shard's minute report.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgHealth {
    pub org_id: String,
    pub sessions: u32,
    pub running_turns: u32,
    pub queued: u32,
    /// Distinct agents with a running turn.
    pub agents_working: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedAck {
    pub source: String,
    pub incarnation: u64,
    /// `(index, ordinal)` of the last record stored.
    pub stored_through: (u64, u32),
}

/// `POST` [`FEED_HEALTH_PATH`]: one bounded population part, or explicit finalize.
/// The header and primary position remain those of the original Raft record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedHealthPart {
    pub data_plane: String,
    pub source: String,
    pub incarnation: u64,
    pub record: FeedRecord,
    pub org_count: u64,
    pub population_sha256: String,
    /// None finalizes the population after every fixed-size part is durable.
    pub part_index: Option<u32>,
    pub part_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedHealthPartAck {
    #[serde(flatten)]
    pub feed: FeedAck,
    pub stored_part: Option<u32>,
    pub next_part: u32,
    pub complete: bool,
}

/// `POST` [`FEED_REPLAY_PATH`]: resend from the shipped log.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedReplay {
    pub command_id: String,
    pub source: String,
    pub incarnation: u64,
    pub from_index: u64,
}

// ------------------------------------------------------- session reads

/// `GET /v1/namespaces/{ns}/sessions/{id}/reads/trace`: the trace rows of one
/// session, computed by the data plane from its events with the fold the
/// control plane keeps for a v1 session, so the control plane serves the
/// Trace view of both with one code path.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionTraceRows {
    pub turn_count: i32,
    /// In turn order.
    pub turns: Vec<crate::trace::TraceTurnRow>,
    /// In `(turn_no, step_no)` order.
    pub steps: Vec<crate::trace::TraceStepRow>,
    /// Child sessions of `spawn_agent` calls, by tool call id.
    #[serde(default)]
    pub children: Vec<(String, String)>,
}

/// One committed
/// event of a session, as the session stream serves it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionEventRow {
    pub id: String,
    pub sequence: i32,
    pub event_type: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    /// The event's context (its turn, input message), as the stream
    /// serves it. Absent from a shard older than the field.
    #[serde(default)]
    pub context: Value,
    pub data: Value,
}

/// Rows one `events` session read returns at most.
pub const SESSION_EVENTS_MAX_ROWS: usize = 1_000;

/// Bytes of rows one `events` session read returns at most, by their JSON
/// size; one larger row still comes back alone.
///
/// Decision (user 2026-12-04, after a single events read ran a server pod
/// out of memory): every event read is bounded by bytes as well as rows, on
/// the gateway that gathers the rows and on the control plane that holds
/// them. A row count alone is no bound when one model call writes 300 KB.
pub const SESSION_EVENTS_MAX_BYTES: usize = 4 << 20;

/// The `events` session read asked with `paged=1`: its rows, and whether
/// rows in the range remain (the read stopped at a bound). Without
/// `paged=1` the read answers the bare rows, as gateways before it did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionEventPage {
    pub events: Vec<SessionEventRow>,
    #[serde(default)]
    pub more: bool,
}

// ------------------------------------------------------------ org tokens

/// Every org token signing key id starts with this, which tells an org token
/// from another issuer's JWT of the same algorithm.
pub const ORG_TOKEN_KID_PREFIX: &str = "dpk_";

/// The claims of an org token: an ES384 JWT the control plane signs and
/// the edge and gateways verify with its JWKS, with no call back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgTokenClaims {
    /// User id or API key id.
    pub sub: String,
    pub org: String,
    /// The data plane the edge routes the org to.
    pub dp: String,
    /// Roles and scopes, space separated (`sessions:write admin`).
    pub scope: String,
    pub iat: i64,
    /// About ten minutes after `iat`.
    pub exp: i64,
    /// Token id, for audit.
    pub jti: String,
}

#[cfg(test)]
mod tests {

    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;
    #[cfg(not(feature = "runtime"))]
    #[test]
    fn runtime_policy_cannot_be_silently_skipped_by_a_lean_reader() {
        let change = serde_json::json!({"kind": "RuntimePolicy"});
        let update = super::ConfigUpdate {
            epoch: 1,
            version: 1,
            base_version: 0,
            changes: vec![change],
        };
        assert!(update.required_features().is_err());
    }

    #[cfg(feature = "runtime")]
    #[test]
    fn typed_runtime_policy_requires_the_negotiated_runtime_feature() {
        let change = super::ConfigChange::RuntimePolicy(Default::default());
        let wire = change.to_value();
        assert_eq!(super::ConfigChange::parse(&wire), Some(change));
        let update = super::ConfigUpdate {
            epoch: 1,
            version: 1,
            base_version: 0,
            changes: vec![wire],
        };
        assert_eq!(
            update.required_features().unwrap(),
            [super::INJECTED_RUNTIME_SERVICES].into_iter().collect()
        );
    }

    #[test]
    fn a_schedule_fire_requires_the_protected_endpoint_without_any_sibling_summary() {
        let batch: FeedBatch = serde_json::from_value(json!({
            "data_plane": "dp-1", "source": "shard-1", "incarnation": 1,
            "records": [{
                "index": 5, "ordinal": 0, "org_id": "org-1", "at_unix_ms": 7,
                "type": "ScheduleFire", "session_id": "session-1", "schedule_id": "schedule-1",
                "message_id": "message-1", "text": "brief", "metadata": {"source": "schedule"}
            }]
        }))
        .unwrap();
        assert_eq!(batch.records.len(), 1);
        assert!(batch.records[0].record.needs_mutable_endpoint());
        // Replay decodes the archived record through the same predicate as live delivery.
        let replay: FeedBatch =
            serde_json::from_value(serde_json::to_value(&batch).unwrap()).unwrap();
        assert!(replay.records[0].record.needs_mutable_endpoint());
        assert!(!Record::Unknown.needs_mutable_endpoint());
    }

    #[test]
    fn readers_ignore_what_they_do_not_know() {
        let capabilities: LinkCapabilities = serde_json::from_value(json!({
            "features": ["future.feature"], "future_field": true
        }))
        .unwrap();
        assert!(capabilities.supports("future.feature"));
        assert!(!capabilities.supports(SECRET_SOURCE_ENV));
        let legacy: LinkCapabilities = serde_json::from_value(json!({})).unwrap();
        assert_eq!(legacy, LinkCapabilities::default());
        let grant: AllowanceGrant = serde_json::from_value(json!({
            "grant_id": "g", "granted_micros": 5, "spend_until_unix_ms": 9,
            "reason": null, "a_new_field": true
        }))
        .unwrap();
        assert_eq!(grant.per_call_micros, None);
        assert_eq!(
            ConfigChange::parse(&json!({ "kind": "Webhook", "id": "w" })),
            None,
            "a change of a kind not known here is skipped"
        );
        let record: FeedRecord = serde_json::from_value(json!({
            "index": 1, "ordinal": 0, "org_id": "o", "at_unix_ms": 0,
            "type": "Anomaly", "sessions": 3
        }))
        .unwrap();
        assert_eq!(record.record, Record::Unknown);
    }

    #[test]
    fn changes_round_trip() {
        for change in [
            json!({
                "kind": "Agent", "agent_id": "a", "revision": 2, "format": 1,
                "package": { "name": "a", "instructions": "x" }
            }),
            json!({
                "kind": "Secret", "secret_id": "s", "revision": 3,
                "ciphertext": "AA==", "nonce": "AA==", "data_key_id": "k"
            }),
            json!({
                "kind": "Connection", "connection_id": "c", "connection_kind": "github",
                "settings": { "org": "x" }, "token_secret_id": "s", "refresh_owner": "DataPlane"
            }),
            json!({
                "kind": "Policy", "limits": {}, "egress": {},
                "placement": { "kind": "Dedicated", "pool": "p" }, "features": ["s1"]
            }),
            json!({
                "kind": "Policy", "limits": {}, "egress": {},
                "placement": { "kind": "Dedicated", "pool": "p" }, "features": [],
                "events": ["turn.completed"]
            }),
            json!({ "kind": "Removal", "of": "agent", "id": "a" }),
        ] {
            let parsed = ConfigChange::parse(&change).unwrap();
            assert_eq!(parsed.to_value(), change);
        }
    }

    #[test]
    fn a_usage_record_keeps_older_writers_readable() {
        // Step 6's shards wrote usage without `agent_hash`.
        let record: FeedRecord = serde_json::from_value(json!({
            "index": 4, "ordinal": 1, "org_id": "o", "at_unix_ms": 7,
            "type": "Usage", "session_id": "s", "turn_id": "t",
            "attempt_id": "a", "agent_id": "g", "provider": "p", "model": "m",
            "input_tokens": 1, "output_tokens": 2, "cached_tokens": 0,
            "cost_micros": 10, "kind": "model"
        }))
        .unwrap();
        let Record::Usage { agent_hash, .. } = record.record else {
            panic!("usage");
        };
        assert_eq!(agent_hash, "");
    }
}

#[path = "dataplane_health_digest.rs"]
mod health_digest;
pub use health_digest::{
    HEALTH_PART_ORGS, HealthOrgDigest, HealthPartsDigest, HealthPopulationDigest,
};
