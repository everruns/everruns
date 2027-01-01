//! What a shard keeps for its link to the control plane, as replicated state
//! (cp-dp-protocol.md): each org's config (directory shard only) and the
//! feed records not yet acknowledged.
//!
//! Decisions:
//! - Config applies in the directory shard's Raft, so the ordering rules
//!   (in order per org, a new epoch only as a full snapshot, an older epoch
//!   refused) hold across leader changes: a retried `PUT` lands on the
//!   applied version and is answered `AlreadyApplied`.
//! - Agent revisions are kept whole in the directory shard's state for now:
//!   they are small, and a session copies its revision's package when it
//!   is created, so a later revision or a removal never changes a session
//!   that started on the old one. They move to the object store when
//!   packages grow (step 7).
//! - Feed records are made at apply from committed events, numbered by the
//!   Raft index of their entry and their position in it, and stay in state
//!   until the control plane acknowledges them, so a new leader resends
//!   exactly what the old one had not delivered, under the same ids.

use std::collections::{BTreeMap, VecDeque};

use everruns_core::events::{Event, EventData};
use serde::{Deserialize, Serialize};

use crate::dp::{
    AgentDefinition, CommandAck, CommandStatus, ConfigAck, ConfigChange, ConfigDiff, ConfigKnown,
    ConfigUpdate, Connection, FeedRecord, OrgDelete, OrgEnable, OrgExport, OrgState,
    OrgStateCommand, Record, SealedSecret, TenantPolicy,
};
use crate::state::SessionState;

/// Every org's config, in the directory shard.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Orgs {
    pub orgs: BTreeMap<String, OrgConfig>,
    /// The event types each org taps (`tap.rs`), as the directory shard's
    /// policies say; every shard holds them.
    #[serde(default)]
    pub taps: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrgConfig {
    pub epoch: u64,
    pub applied_version: u64,
    /// Fork source CAS for every credential/key/config mutation after protocol4.
    /// Independent of CP versions: refreshes and scoped cleanup also advance it.
    #[serde(default, skip_serializing_if = "credential_revision_is_zero")]
    pub credential_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_quota: Option<crate::schedule_quota::Ledger>,
    /// The current revision of each agent.
    pub agents: BTreeMap<String, AgentDefinition>,
    /// The newest revision of each tenant secret, sealed.
    #[serde(default)]
    pub secrets: BTreeMap<String, SealedSecret>,
    #[serde(default)]
    pub connections: BTreeMap<String, Connection>,
    #[serde(default)]
    pub policy: TenantPolicy,
    /// Controller-owned runtime choices, decoded before protocol-5 emission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_policy: Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>,
    /// Set by `OrgEnable`: the org's data key, wrapped with the data
    /// plane's key. Executors unwrap it to unseal the org's secrets.
    #[serde(default)]
    pub data_key: Option<WrappedKey>,
    #[serde(default)]
    pub state: Option<OrgState>,
    #[serde(default)]
    pub suspended_reason: Option<String>,
    /// Deleted: a tombstone; new sessions and config are refused.
    #[serde(default)]
    pub deleted: bool,
    /// Admin commands by id, newest last; the oldest are dropped past
    /// [`COMMANDS_KEPT`].
    #[serde(default)]
    pub commands: VecDeque<CommandStatus>,
    /// What a restored control plane's first snapshot lacked, set aside
    /// for an operator to keep or drop (`everruns-server dataplane reconcile`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leftovers: Option<crate::dp::ConfigLeftovers>,
    /// Secrets an executor is refreshing now (`secrets.rs`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refreshing: BTreeMap<String, crate::secrets::Lease>,
    /// What agentd keeps for the org as a group (`group.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<crate::group::Group>,
}

fn credential_revision_is_zero(value: &u64) -> bool {
    *value == 0
}

/// An org's data key as `OrgEnable` delivered it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WrappedKey {
    pub data_key_id: String,
    /// Base64: nonce (12 bytes) then ciphertext.
    pub wrapped: String,
}

/// Admin command statuses kept per org, for `GET .../commands/{id}`.
pub const COMMANDS_KEPT: usize = 64;

impl OrgConfig {
    /// Suspended or deleted: no new turn starts for the org's sessions.
    pub fn stopped(&self) -> bool {
        self.deleted || self.state == Some(OrgState::Suspended)
    }

    pub fn command(&self, id: &str) -> Option<&CommandStatus> {
        self.commands.iter().find(|c| c.command_id == id)
    }

    fn record(&mut self, status: CommandStatus) {
        if let Some(slot) = self
            .commands
            .iter_mut()
            .find(|c| c.command_id == status.command_id)
        {
            *slot = status;
            return;
        }
        self.commands.push_back(status);
        while self.commands.len() > COMMANDS_KEPT {
            self.commands.pop_front();
        }
    }

    /// What this org holds that `known` (a restored control plane's view)
    /// does not: newer revisions count as unknown too.
    pub fn diff(&self, known: &ConfigKnown) -> ConfigDiff {
        let agents: BTreeMap<&str, u64> = known
            .agents
            .iter()
            .map(|(id, r)| (id.as_str(), *r))
            .collect();
        let secrets: BTreeMap<&str, u64> = known
            .secrets
            .iter()
            .map(|(id, r)| (id.as_str(), *r))
            .collect();
        ConfigDiff {
            agents: self
                .agents
                .values()
                .filter(|a| {
                    agents
                        .get(a.agent_id.as_str())
                        .is_none_or(|r| a.revision > *r)
                })
                .map(|a| (a.agent_id.clone(), a.revision))
                .collect(),
            secrets: self
                .secrets
                .values()
                .filter(|s| {
                    secrets
                        .get(s.secret_id.as_str())
                        .is_none_or(|r| s.revision > *r)
                })
                .map(|s| (s.secret_id.clone(), s.revision))
                .collect(),
            connections: self
                .connections
                .keys()
                .filter(|c| !known.connections.contains(c))
                .cloned()
                .collect(),
        }
    }
}

/// An admin command for one org, applied in the directory shard's Raft.
// Large only when a dependency turns on `serde_json/preserve_order`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "admin")]
pub enum AdminCommand {
    Enable(OrgEnable),
    State(OrgStateCommand),
    Delete(OrgDelete),
    /// An export started; its status moves through [`AdminCommand::Progress`].
    Export(OrgExport),
    /// A long command's progress, from whoever runs it.
    Progress(CommandStatus),
    /// Forget the leftovers of a control plane restore.
    ClearLeftovers(crate::dp::ClearLeftovers),
}

impl AdminCommand {
    pub fn command_id(&self) -> &str {
        match self {
            AdminCommand::Enable(OrgEnable { command_id, .. })
            | AdminCommand::State(OrgStateCommand { command_id, .. })
            | AdminCommand::Delete(OrgDelete { command_id })
            | AdminCommand::Export(OrgExport { command_id, .. })
            | AdminCommand::Progress(CommandStatus { command_id, .. })
            | AdminCommand::ClearLeftovers(crate::dp::ClearLeftovers { command_id }) => command_id,
        }
    }
}

/// What `config` holds that `update` (a new epoch's full snapshot) lacks
/// or holds at an older revision. A secret the data plane refreshed itself
/// is not among them: the snapshot keeps it anyway.
fn leftovers(config: &OrgConfig, update: &ConfigUpdate) -> crate::dp::ConfigLeftovers {
    let mut agents = BTreeMap::new();
    let mut secrets = BTreeMap::new();
    let mut connections = std::collections::BTreeSet::new();
    for change in update.changes.iter().filter_map(ConfigChange::parse) {
        match change {
            ConfigChange::Agent(a) => {
                agents.insert(a.agent_id, a.revision);
            }
            ConfigChange::Secret(s) => {
                secrets.insert(s.secret_id, s.revision);
            }
            ConfigChange::Connection(c) => {
                connections.insert(c.connection_id);
            }
            _ => {}
        }
    }
    crate::dp::ConfigLeftovers {
        epoch: update.epoch,
        agents: config
            .agents
            .values()
            .filter(|a| agents.get(&a.agent_id).is_none_or(|r| a.revision > *r))
            .cloned()
            .collect(),
        secrets: config
            .secrets
            .values()
            .filter(|s| !secrets.contains_key(&s.secret_id))
            .cloned()
            .collect(),
        connections: config
            .connections
            .values()
            .filter(|c| !connections.contains(&c.connection_id))
            .cloned()
            .collect(),
    }
}

impl Orgs {
    /// Apply `update` to `org` by the protocol's ordering rules.
    pub fn apply(&mut self, org: &str, update: &ConfigUpdate) -> ConfigAck {
        let config = self.orgs.entry(org.to_owned()).or_default();
        let full = update.base_version == 0;
        if config.deleted {
            // A deleted org takes no config; the control plane stops its
            // outbox when it deletes the org.
            return ConfigAck::StaleEpoch {
                epoch: config.epoch.max(update.epoch),
            };
        }
        if update.epoch < config.epoch {
            return ConfigAck::StaleEpoch {
                epoch: config.epoch,
            };
        }
        let applied_version = config.applied_version;
        if update.epoch > config.epoch {
            // A restored control plane: only a full snapshot starts it.
            if !full {
                return ConfigAck::NeedFullSnapshot { applied_version };
            }
        } else if update.version <= applied_version {
            return ConfigAck::AlreadyApplied { applied_version };
        } else if !full && update.base_version != applied_version {
            return ConfigAck::NeedFullSnapshot { applied_version };
        }
        if full && update.epoch > config.epoch {
            // A restored control plane's first snapshot: what it lacks is
            // set aside, not lost (decision 6 of step 9).
            let leftovers = leftovers(config, update);
            if !leftovers.is_empty() {
                config.leftovers = Some(leftovers);
            }
        }
        if full {
            // A full snapshot replaces the org's config. A secret the data
            // plane refreshed itself (higher revision) survives it.
            config.agents.clear();
            config.connections.clear();
            config.policy = TenantPolicy::default();
            config.runtime_policy = None;
            let refreshed: Vec<SealedSecret> = update
                .changes
                .iter()
                .filter_map(ConfigChange::parse)
                .filter_map(|c| match c {
                    ConfigChange::Secret(s) => Some(s),
                    _ => None,
                })
                .filter_map(|s| {
                    config
                        .secrets
                        .get(&s.secret_id)
                        .filter(|held| held.revision > s.revision)
                        .cloned()
                })
                .collect();
            config.secrets.clear();
            for secret in refreshed {
                config.secrets.insert(secret.secret_id.clone(), secret);
            }
        }
        for change in update.changes.iter().filter_map(ConfigChange::parse) {
            match change {
                ConfigChange::Agent(agent) => {
                    // A revision's card may arrive after the revision
                    // itself (an agent published before the catalog,
                    // parity gap 9); the package of a revision never
                    // changes.
                    let newer = config.agents.get(&agent.agent_id).is_none_or(|current| {
                        agent.revision > current.revision
                            || (agent.revision == current.revision && agent.card != current.card)
                    });
                    if newer {
                        config.agents.insert(agent.agent_id.clone(), agent);
                    }
                }
                ConfigChange::Secret(secret) => {
                    let newer = config
                        .secrets
                        .get(&secret.secret_id)
                        .is_none_or(|current| secret.revision > current.revision);
                    if newer {
                        config.secrets.insert(secret.secret_id.clone(), secret);
                    }
                }
                ConfigChange::Connection(connection) => {
                    config
                        .connections
                        .insert(connection.connection_id.clone(), connection);
                }
                ConfigChange::Policy(policy) => config.policy = policy,
                ConfigChange::RuntimePolicy(policy) => config.runtime_policy = Some(policy),
                ConfigChange::Removal { of, id } => match of.as_str() {
                    "agent" => {
                        config.agents.remove(&id);
                    }
                    "secret" => {
                        config.secrets.remove(&id);
                    }
                    "policy" if id == "runtime" => {
                        config.runtime_policy = None;
                    }
                    "connection" => {
                        config.connections.remove(&id);
                    }
                    _ => {}
                },
            }
        }
        config.epoch = update.epoch;
        config.applied_version = update.version;
        ConfigAck::Ok {
            applied_version: update.version,
        }
    }
}

impl Orgs {
    /// Apply an admin command to `org`. Idempotent by `command_id`: a
    /// command already recorded is acknowledged again without effect.
    pub fn admin(&mut self, org: &str, command: AdminCommand) -> CommandAck {
        let config = self.orgs.entry(org.to_owned()).or_default();
        let done = |id: &str| CommandStatus {
            command_id: id.to_owned(),
            state: "done".into(),
            progress: Some(1.0),
            error: None,
        };
        let ack = |id: &str| CommandAck {
            command_id: id.to_owned(),
            accepted: true,
            error: None,
        };
        let id = command.command_id().to_owned();
        if let AdminCommand::Progress(status) = command {
            // Finished commands don't move again.
            if config.command(&id).is_none_or(|c| c.state == "running") {
                config.record(status);
            }
            return ack(&id);
        }
        if config.command(&id).is_some() {
            return ack(&id);
        }
        if config.deleted {
            return CommandAck {
                command_id: id,
                accepted: false,
                error: Some("the org is deleted".into()),
            };
        }
        match command {
            AdminCommand::Enable(enable) => {
                // Command history is bounded. A re-enable after eviction must
                // not rotate the key while existing secrets still use it.
                if config
                    .data_key
                    .as_ref()
                    .is_some_and(|key| key.data_key_id != enable.data_key_id)
                {
                    return CommandAck {
                        command_id: id,
                        accepted: false,
                        error: Some("the org already has a different data key".into()),
                    };
                }
                if config.data_key.is_none() {
                    config.data_key = Some(WrappedKey {
                        data_key_id: enable.data_key_id,
                        wrapped: enable.wrapped_data_key,
                    });
                }
                config.policy = enable.policy;
                config.state.get_or_insert(OrgState::Active);
                config.record(done(&id));
            }
            AdminCommand::State(state) => {
                config.state = Some(state.state);
                config.suspended_reason = match state.state {
                    OrgState::Suspended => state.reason,
                    OrgState::Active => None,
                };
                config.record(done(&id));
            }
            AdminCommand::ClearLeftovers(_) => {
                config.leftovers = None;
                config.record(done(&id));
            }
            AdminCommand::Delete(_) => {
                config.deleted = true;
                config.agents.clear();
                config.secrets.clear();
                config.connections.clear();
                config.data_key = None;
                config.record(done(&id));
            }
            AdminCommand::Export(_) => config.record(CommandStatus {
                command_id: id.clone(),
                state: "running".into(),
                progress: Some(0.0),
                error: None,
            }),
            AdminCommand::Progress(_) => {}
        }
        ack(&id)
    }

    /// The orgs whose sessions may not start new turns, and the reason.
    /// The orgs whose policy taps events, and the types (directory shard).
    pub fn policy_taps(&self) -> BTreeMap<String, Vec<String>> {
        self.orgs
            .iter()
            .filter(|(_, c)| !c.policy.events.is_empty())
            .map(|(org, c)| (org.clone(), c.policy.events.clone()))
            .collect()
    }

    /// Groups that cap their running turns (`group.rs`).
    pub fn turn_limits(&self) -> BTreeMap<String, u32> {
        self.orgs
            .iter()
            .filter_map(|(org, c)| Some((org.clone(), c.group.as_ref()?.max_turns?)))
            .collect()
    }

    pub fn stopped(&self) -> BTreeMap<String, String> {
        self.orgs
            .iter()
            .filter(|(_, c)| c.stopped())
            .map(|(org, c)| {
                let why = if c.deleted {
                    "deleted".to_owned()
                } else {
                    c.suspended_reason
                        .clone()
                        .unwrap_or_else(|| "suspended".into())
                };
                (org.clone(), why)
            })
            .collect()
    }
}

/// Feed records waiting for the control plane's acknowledgement.
/// What the leader measured on its shard's nodes for one minute
/// (`Command::Report`). Carried in the command, so the record it becomes
/// is the same on every replica.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeReport {
    pub minute_unix_ms: i64,
    /// When the leader measured, the record's own time. Decision: not the
    /// minute it describes, which is a minute older and would read as feed
    /// lag on the control plane.
    #[serde(default)]
    pub at_unix_ms: i64,
    pub term: u64,
    pub leader: String,
    pub nodes: u32,
    pub nodes_answering: u32,
    pub rss_peak_bytes: u64,
    pub memory_limit_bytes: u64,
    pub cpu_peak_cores: f32,
    pub cpu_limit_cores: f32,
    pub admit_p99_ms: u32,
    pub ship_lag_p99_ms: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Feed {
    pub records: VecDeque<FeedRecord>,
    /// `(index, ordinal)` of the last record acknowledged.
    #[serde(default)]
    pub acked: (u64, u32),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custody: Option<crate::event_custody::Seal>,
}

/// Apply a config update in the directory shard; a new version goes on
/// the feed as `ConfigApplied`.
pub fn config(
    orgs: &mut Orgs,
    feed: &mut Feed,
    index: u64,
    org: &str,
    update: &ConfigUpdate,
    now_ms: i64,
) -> crate::state::Response {
    // Known authority data must never be skipped as an unknown future kind,
    // including direct proposals that bypass the HTTP config handler.
    if update.changes.iter().any(|change| {
        change.get("kind").and_then(serde_json::Value::as_str) == Some("RuntimePolicy")
            && !matches!(
                ConfigChange::parse(change),
                Some(ConfigChange::RuntimePolicy(_))
            )
    }) {
        return crate::state::Response::Rejected {
            reason: "invalid typed runtime policy".into(),
        };
    }
    let ack = orgs.apply(org, update);
    if let ConfigAck::Ok { applied_version } = ack {
        let record = Record::ConfigApplied {
            version: applied_version,
        };
        feed.push(index, org, now_ms, record);
    }
    crate::state::Response::Value {
        value: serde_json::to_value(ack).unwrap_or_default(),
    }
}

/// Apply an admin command in the directory shard; a suspension goes on the
/// feed once.
pub fn admin(
    orgs: &mut Orgs,
    feed: &mut Feed,
    index: u64,
    org: &str,
    command: AdminCommand,
    now_ms: i64,
) -> crate::state::Response {
    let suspends = matches!(
        &command,
        AdminCommand::State(c) if c.state == crate::dp::OrgState::Suspended
    );
    let fresh = orgs
        .orgs
        .get(org)
        .is_none_or(|c| c.command(command.command_id()).is_none());
    let ack = orgs.admin(org, command);
    if suspends && fresh && ack.accepted {
        let record = Record::OrgEvent {
            kind: "suspended".into(),
            detail: String::new(),
        };
        feed.push(index, org, now_ms, record);
    }
    crate::state::Response::Value {
        value: serde_json::to_value(ack).unwrap_or_default(),
    }
}

/// What one waiting feed record holds in memory, for the memory ledger.
///
/// Decision: an estimate per record, not a sum kept in replicated state. A
/// usage record (the bulk of the feed) is a struct of ten fields with
/// short strings; parsed, about 300 to 500 bytes. A count times a constant
/// is the same on every replica and costs nothing to keep current.
pub const FEED_RECORD_BYTES: u64 = 512;

impl Feed {
    /// Memory the records waiting for the control plane hold, estimated.
    pub fn held_bytes(&self) -> u64 {
        self.records.len() as u64 * FEED_RECORD_BYTES
    }

    pub fn push(&mut self, index: u64, org: &str, at_unix_ms: i64, record: Record) {
        let ordinal = match self.records.back() {
            Some(last) if last.index == index => last.ordinal + 1,
            _ => 0,
        };
        self.records.push_back(FeedRecord {
            index,
            ordinal,
            org_id: org.to_owned(),
            at_unix_ms,
            labels: Default::default(),
            record,
        });
    }

    /// Drop the records the control plane stored, through `through`.
    pub fn ack(&mut self, through: (u64, u32)) {
        if self
            .custody
            .as_ref()
            .is_some_and(|seal| through >= seal.through)
        {
            self.custody = None;
        }
        while self
            .records
            .front()
            .is_some_and(|r| (r.index, r.ordinal) <= through)
        {
            self.records.pop_front();
        }
        self.acked = self.acked.max(through);
    }

    /// The records `session`'s committed `event` makes for its tenant.
    pub fn observe(&mut self, index: u64, session: &str, s: &SessionState, event: &Event) {
        let Some(org) = s.tenant.as_deref() else {
            return;
        };
        let EventData::LlmGeneration(data) = &event.data else {
            return;
        };
        let at = event.ts.timestamp_millis();
        let usage = data.metadata.usage.as_ref();
        let cost = usage
            .and_then(|u| u.effective_cost_usd())
            .map(|usd| (usd * 1_000_000.0).ceil() as i64)
            .unwrap_or(0);
        let record = Record::Usage {
            session_id: session.to_owned(),
            turn_id: event
                .context
                .turn_id
                .map(|t| t.to_string())
                .unwrap_or_default(),
            // The event's id is stable: a replay of the same entry
            // makes the same id, so usage is billed once.
            attempt_id: event.id.to_string(),
            unresolved: false,
            agent_id: s.agent.clone(),
            provider: data.metadata.provider.clone().unwrap_or_default(),
            model: data.metadata.model.clone(),
            input_tokens: usage.map_or(0, |u| u64::from(u.input_tokens)),
            output_tokens: usage.map_or(0, |u| u64::from(u.output_tokens)),
            cached_tokens: usage.and_then(|u| u.cache_read_tokens).map_or(0, u64::from),
            cost_micros: cost,
            kind: "model".into(),
            agent_hash: String::new(),
        };
        self.push(index, org, at, record);
    }

    /// The minute report for Monitoring (`Record::Health`, no tenant): the
    /// leader's node measurements in `measured`, the population counted
    /// here from replicated state so every replica builds the same record.
    pub fn report<'a>(
        &mut self,
        index: u64,
        sessions: impl Iterator<Item = &'a SessionState>,
        forwarded: usize,
        measured: &NodeReport,
    ) {
        #[derive(Default)]
        struct Org<'s> {
            row: crate::dp::OrgHealth,
            working: std::collections::BTreeSet<&'s str>,
        }
        let (mut total, mut running, mut queued, mut resumed) = (0u32, 0u32, 0u32, 0u32);
        let mut orgs: BTreeMap<&str, Org<'_>> = BTreeMap::new();
        for s in sessions {
            let (run, q) = (s.turn_running(), s.queued() as u32);
            total += 1;
            running += u32::from(run);
            queued += q;
            resumed += u32::from(run && s.authority.attempts > 1);
            let Some(tenant) = s.tenant.as_deref() else {
                continue;
            };
            let org = orgs.entry(tenant).or_default();
            org.row.sessions += 1;
            org.row.running_turns += u32::from(run);
            org.row.queued += q;
            if run {
                org.working.insert(s.agent.as_str());
            }
        }
        let record = Record::Health {
            sessions: total,
            running_turns: running,
            lag_ms: 0,
            minute_unix_ms: measured.minute_unix_ms,
            queued,
            resumed_turns: resumed,
            forwarded: forwarded as u64,
            term: measured.term,
            leader: measured.leader.clone(),
            nodes: measured.nodes,
            nodes_answering: measured.nodes_answering,
            rss_peak_bytes: measured.rss_peak_bytes,
            memory_limit_bytes: measured.memory_limit_bytes,
            cpu_peak_cores: measured.cpu_peak_cores,
            cpu_limit_cores: measured.cpu_limit_cores,
            admit_p99_ms: measured.admit_p99_ms,
            ship_lag_p99_ms: measured.ship_lag_p99_ms,
            orgs: orgs
                .into_iter()
                .map(|(id, o)| crate::dp::OrgHealth {
                    org_id: id.to_owned(),
                    agents_working: o.working.len() as u32,
                    ..o.row
                })
                .collect(),
        };
        self.push(index, "", measured.at_unix_ms, record);
    }

    /// `session` recorded a turn's outcome: its summary for the tenant.
    /// Decision: the summary follows the outcome record, not the terminal
    /// event, because the turn count moves with the outcome.
    ///
    /// Decision: the summary's version is the session's last event
    /// sequence with the legacy branch-time high half. Protocol four also
    /// sends the full opaque branch: only its current-fleet proof authorizes
    /// a replacement across restores. Moves preserve the branch and identity.
    pub fn turn_finished(&mut self, index: u64, session: &str, s: &SessionState, active4: bool) {
        self.session_summary(index, session, s, active4, false);
    }
    pub(crate) fn project_session(
        &mut self,
        index: u64,
        session: &str,
        s: &SessionState,
        active4: bool,
    ) {
        self.session_summary(index, session, s, active4, true);
    }
    fn session_summary(
        &mut self,
        index: u64,
        session: &str,
        s: &SessionState,
        active4: bool,
        projection_only: bool,
    ) {
        let Some(org) = s.tenant.as_deref() else {
            return;
        };
        let terminal = |e: &&Event| crate::authority::is_terminal(&e.data);
        let last = if active4 {
            // The bounded authority cache survives resident event offload and
            // travels in restore images. No history hydration inside Raft apply.
            s.events
                .iter()
                .chain(s.authority.terminal.values())
                .filter(terminal)
                .max_by_key(|event| event.sequence)
        } else {
            s.events.iter().rev().find(terminal)
        };
        let (status, last_turn) = match last.map(|e| &e.data) {
            Some(EventData::TurnFailed(_)) => ("failed", "failed"),
            Some(EventData::TurnSealed(_)) => ("failed", "failed"),
            Some(EventData::TurnCancelled(_)) => ("idle", "cancelled"),
            Some(_) => ("idle", "completed"),
            None => ("idle", ""),
        };
        let at = last.map_or(s.created_ms, |e| e.ts.timestamp_millis());
        let record = Record::Session {
            session_id: session.to_owned(),
            history_branch: (active4 && crate::state::mutable_recovery::marker(s).is_some())
                .then_some(s.branch),
            projection_only: active4 && projection_only,
            session_version: (s.branch & !u64::from(u32::MAX))
                | s.last_sequence().unwrap_or(0).max(0) as u64,
            agent_id: s.agent.clone(),
            status: status.into(),
            created_unix_ms: s.created_ms,
            last_activity_unix_ms: at,
            turns: s.turns_completed(),
            title: String::new(),
            cost_micros: 0,
            last_turn: last_turn.into(),
        };
        self.push(index, org, at, record);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn a_sealed_turn_reports_a_failed_session_to_the_control_plane() {
        use everruns_contracts::typed_id::{SessionId, TurnId};
        use everruns_core::events::{EventContext, TurnSealedData};

        let session = SessionId::new();
        let mut event = Event::new(
            session,
            EventContext::default(),
            TurnSealedData {
                turn_id: TurnId::new(),
                reason: "budget".into(),
                detail: None,
                iterations: None,
                usage: None,
            },
        );
        event.sequence = Some(1);
        let state = SessionState {
            tenant: Some("org".into()),
            events: vec![event],
            ..Default::default()
        };
        let mut feed = Feed::default();
        feed.turn_finished(5, &session.to_string(), &state, false);
        let Record::Session {
            status, last_turn, ..
        } = &feed.records[0].record
        else {
            panic!("expected session feed record");
        };
        assert_eq!(status, "failed");
        assert_eq!(last_turn, "failed");
    }

    fn agent(id: &str, revision: u64) -> serde_json::Value {
        json!({ "kind": "Agent", "agent_id": id, "revision": revision,
                "package": { "name": id, "instructions": format!("r{revision}") } })
    }

    fn update(
        epoch: u64,
        version: u64,
        base: u64,
        changes: Vec<serde_json::Value>,
    ) -> ConfigUpdate {
        ConfigUpdate {
            epoch,
            version,
            base_version: base,
            changes,
        }
    }

    #[test]
    fn malformed_runtime_policy_is_rejected_without_mutating_config_or_feed() {
        let mut orgs = Orgs::default();
        let mut feed = Feed::default();
        let malformed = update(1, 1, 0, vec![json!({"kind":"RuntimePolicy","egress":true})]);
        assert!(matches!(
            config(&mut orgs, &mut feed, 1, "o", &malformed, 0),
            crate::state::Response::Rejected { .. }
        ));
        assert!(orgs.orgs.is_empty());
        assert!(feed.records.is_empty());
    }

    #[test]
    fn typed_runtime_policy_replaces_revoked_grants_and_removed_people() {
        let mut orgs = Orgs::default();
        let mut policy = everruns_contracts::runtime::runtime_policy::RuntimePolicy::default();
        policy.egress.open = true;
        policy
            .personal_approval
            .insert("owner".into(), Default::default());
        let first = ConfigChange::RuntimePolicy(policy).to_value();
        assert!(matches!(
            orgs.apply("o", &update(1, 1, 0, vec![first])),
            ConfigAck::Ok { .. }
        ));
        assert!(orgs.orgs["o"].runtime_policy.as_ref().unwrap().egress.open);
        let revoked = ConfigChange::RuntimePolicy(Default::default()).to_value();
        orgs.apply("o", &update(1, 2, 1, vec![revoked]));
        let stored = orgs.orgs["o"].runtime_policy.as_ref().unwrap();
        assert!(!stored.egress.open);
        assert!(stored.personal_approval.is_empty());
        let snapshot = serde_json::to_vec(&orgs).unwrap();
        let restored: Orgs = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(
            restored.orgs["o"].runtime_policy,
            orgs.orgs["o"].runtime_policy
        );
        orgs.apply("o", &update(1, 3, 0, vec![]));
        assert!(
            orgs.orgs["o"].runtime_policy.is_none(),
            "full snapshots cannot retain omitted grants"
        );
    }

    #[test]
    fn config_applies_in_order_and_once() {
        let mut orgs = Orgs::default();
        let ok = |v| ConfigAck::Ok { applied_version: v };
        assert_eq!(
            orgs.apply("o", &update(1, 1, 0, vec![agent("a", 1)])),
            ok(1)
        );
        assert_eq!(
            orgs.apply("o", &update(1, 2, 1, vec![agent("a", 2)])),
            ok(2)
        );
        assert_eq!(
            orgs.apply("o", &update(1, 2, 1, vec![agent("a", 2)])),
            ConfigAck::AlreadyApplied { applied_version: 2 },
            "a retried PUT"
        );
        assert_eq!(
            orgs.apply("o", &update(1, 4, 3, vec![])),
            ConfigAck::NeedFullSnapshot { applied_version: 2 },
            "a gap"
        );
        assert_eq!(orgs.orgs["o"].agents["a"].revision, 2);
        // Revisions only move forward, whatever order they arrive in.
        assert_eq!(
            orgs.apply("o", &update(1, 3, 2, vec![agent("a", 1)])),
            ok(3)
        );
        assert_eq!(orgs.orgs["o"].agents["a"].revision, 2);
    }

    #[test]
    fn a_restored_control_plane_starts_with_a_full_snapshot() {
        let mut orgs = Orgs::default();
        orgs.apply("o", &update(1, 5, 0, vec![agent("a", 3), agent("b", 1)]));
        assert_eq!(
            orgs.apply("o", &update(2, 1, 1, vec![])),
            ConfigAck::NeedFullSnapshot { applied_version: 5 },
            "a new epoch's first update must be a full snapshot"
        );
        assert_eq!(
            orgs.apply("o", &update(2, 1, 0, vec![agent("a", 3)])),
            ConfigAck::Ok { applied_version: 1 }
        );
        assert!(
            !orgs.orgs["o"].agents.contains_key("b"),
            "the snapshot is whole"
        );
        assert_eq!(
            orgs.apply("o", &update(1, 6, 5, vec![agent("b", 2)])),
            ConfigAck::StaleEpoch { epoch: 2 },
            "the old control plane is refused"
        );
        assert!(!orgs.orgs["o"].agents.contains_key("b"));
        // What the restored control plane lacked is set aside, not served.
        let left = orgs.orgs["o"].leftovers.clone().unwrap();
        assert_eq!(left.epoch, 2);
        assert_eq!(
            left.agents
                .iter()
                .map(|a| (a.agent_id.as_str(), a.revision))
                .collect::<Vec<_>>(),
            [("b", 1)]
        );
        // An operator drops (or keeps, by sending them again) the rest.
        let clear = AdminCommand::ClearLeftovers(crate::dp::ClearLeftovers {
            command_id: "c1".into(),
        });
        assert!(orgs.admin("o", clear).accepted);
        assert!(orgs.orgs["o"].leftovers.is_none());
    }

    #[test]
    fn a_snapshot_in_the_same_epoch_leaves_nothing_aside() {
        let mut orgs = Orgs::default();
        orgs.apply("o", &update(1, 1, 0, vec![agent("a", 1), agent("b", 1)]));
        orgs.apply("o", &update(1, 2, 0, vec![agent("a", 1)]));
        assert!(orgs.orgs["o"].leftovers.is_none(), "a removal, not a loss");
    }

    fn secret(id: &str, revision: u64) -> serde_json::Value {
        json!({ "kind": "Secret", "secret_id": id, "revision": revision,
                "ciphertext": format!("c{revision}"), "nonce": "n", "data_key_id": "k" })
    }

    #[test]
    fn secrets_connections_and_policy_follow_the_same_rules() {
        let mut orgs = Orgs::default();
        let connection = json!({
            "kind": "Connection", "connection_id": "gh", "connection_kind": "github",
            "token_secret_id": "t", "refresh_owner": "DataPlane"
        });
        let policy = json!({ "kind": "Policy", "features": ["stage1"] });
        orgs.apply(
            "o",
            &update(1, 1, 0, vec![secret("t", 2), connection, policy]),
        );
        let config = &orgs.orgs["o"];
        assert_eq!(config.secrets["t"].revision, 2);
        assert_eq!(config.connections["gh"].kind, "github");
        assert_eq!(config.policy.features, vec!["stage1".to_owned()]);

        // An older revision (a delayed or replayed change) never wins.
        orgs.apply("o", &update(1, 2, 1, vec![secret("t", 1)]));
        assert_eq!(orgs.orgs["o"].secrets["t"].ciphertext, "c2");

        // A full snapshot replaces config, but a secret the data plane
        // refreshed itself (newer than the snapshot's) is kept.
        orgs.apply("o", &update(1, 3, 0, vec![secret("t", 1), agent("a", 1)]));
        let config = &orgs.orgs["o"];
        assert_eq!(config.secrets["t"].revision, 2);
        assert!(config.connections.is_empty());
        assert!(config.policy.features.is_empty());

        orgs.apply(
            "o",
            &update(
                1,
                4,
                3,
                vec![json!({ "kind": "Removal", "of": "secret", "id": "t" })],
            ),
        );
        assert!(orgs.orgs["o"].secrets.is_empty());
    }

    fn state(id: &str, state: OrgState) -> AdminCommand {
        AdminCommand::State(OrgStateCommand {
            command_id: id.into(),
            state,
            reason: Some("billing".into()),
        })
    }

    #[test]
    fn admin_commands_apply_once_and_a_deleted_org_takes_nothing() {
        let mut orgs = Orgs::default();
        let enable = AdminCommand::Enable(OrgEnable {
            command_id: "c1".into(),
            wrapped_data_key: "w".into(),
            data_key_id: "k1".into(),
            policy: TenantPolicy::default(),
        });
        assert!(orgs.admin("o", enable.clone()).accepted);
        assert_eq!(orgs.orgs["o"].state, Some(OrgState::Active));

        assert!(orgs.admin("o", state("c2", OrgState::Suspended)).accepted);
        assert_eq!(orgs.stopped()["o"], "billing");
        assert!(orgs.admin("o", state("c3", OrgState::Active)).accepted);
        assert!(orgs.stopped().is_empty());
        // A retried command changes nothing: the org stays active.
        assert!(orgs.admin("o", state("c2", OrgState::Suspended)).accepted);
        assert!(orgs.stopped().is_empty());

        assert!(
            orgs.admin(
                "o",
                AdminCommand::Delete(OrgDelete {
                    command_id: "c4".into()
                })
            )
            .accepted
        );
        assert_eq!(orgs.stopped()["o"], "deleted");
        assert!(orgs.orgs["o"].data_key.is_none());
        let refused = orgs.admin("o", state("c5", OrgState::Active));
        assert!(!refused.accepted);
        assert!(matches!(
            orgs.apply("o", &update(1, 1, 0, vec![agent("a", 1)])),
            ConfigAck::StaleEpoch { .. }
        ));
        assert!(orgs.orgs["o"].agents.is_empty());
    }

    #[test]
    fn reenabling_after_command_history_eviction_preserves_the_data_key() {
        let mut orgs = Orgs::default();
        let enable = |wrapped: &str| {
            AdminCommand::Enable(OrgEnable {
                command_id: "enable-o".into(),
                wrapped_data_key: wrapped.into(),
                data_key_id: "key-o".into(),
                policy: TenantPolicy::default(),
            })
        };
        assert!(orgs.admin("o", enable("original")).accepted);
        let original = orgs.orgs["o"].data_key.clone();
        for i in 0..=COMMANDS_KEPT {
            assert!(
                orgs.admin("o", state(&format!("state-{i}"), OrgState::Active))
                    .accepted
            );
        }
        assert!(orgs.orgs["o"].command("enable-o").is_none());
        assert!(orgs.admin("o", enable("replacement")).accepted);
        assert_eq!(orgs.orgs["o"].data_key, original);
        let different_id = AdminCommand::Enable(OrgEnable {
            command_id: "different-enable".into(),
            wrapped_data_key: "replacement".into(),
            data_key_id: "other-key".into(),
            policy: TenantPolicy::default(),
        });
        assert!(!orgs.admin("o", different_id).accepted);
        assert_eq!(orgs.orgs["o"].data_key, original);
    }

    #[test]
    fn an_export_runs_until_its_progress_finishes_it() {
        let mut orgs = Orgs::default();
        let export = AdminCommand::Export(OrgExport {
            command_id: "e".into(),
            export_id: "x".into(),
        });
        orgs.admin("o", export);
        assert_eq!(orgs.orgs["o"].command("e").unwrap().state, "running");
        let status = |state: &str| {
            AdminCommand::Progress(CommandStatus {
                command_id: "e".into(),
                state: state.into(),
                progress: None,
                error: None,
            })
        };
        orgs.admin("o", status("done"));
        orgs.admin("o", status("failed"));
        assert_eq!(
            orgs.orgs["o"].command("e").unwrap().state,
            "done",
            "a finished command does not move again"
        );
    }

    #[test]
    fn the_diff_names_what_a_restored_control_plane_lost() {
        let mut orgs = Orgs::default();
        orgs.apply(
            "o",
            &update(1, 1, 0, vec![agent("a", 3), agent("b", 1), secret("s", 2)]),
        );
        let known = ConfigKnown {
            agents: vec![("a".into(), 2), ("b".into(), 1)],
            secrets: vec![],
            connections: vec![],
        };
        let diff = orgs.orgs["o"].diff(&known);
        assert_eq!(diff.agents, vec![("a".to_owned(), 3)]);
        assert_eq!(diff.secrets, vec![("s".to_owned(), 2)]);
    }

    #[test]
    fn feed_records_number_by_entry_and_leave_once_acknowledged() {
        let mut feed = Feed::default();
        for (index, n) in [(7, 2), (9, 1)] {
            for _ in 0..n {
                feed.push(index, "o", 0, Record::ConfigApplied { version: 1 });
            }
        }
        let ids: Vec<(u64, u32)> = feed.records.iter().map(|r| (r.index, r.ordinal)).collect();
        assert_eq!(ids, vec![(7, 0), (7, 1), (9, 0)]);
        feed.ack((7, 1));
        assert_eq!(feed.records.len(), 1);
        feed.ack((7, 0));
        assert_eq!(feed.records.len(), 1, "an older ack changes nothing");
        assert_eq!(feed.acked, (7, 1));
    }

    /// The ledger counts every waiting record, and an acknowledgement gives
    /// the memory back; nothing is dropped to make room.
    #[test]
    fn feed_memory_follows_the_waiting_records() {
        let mut feed = Feed::default();
        for index in 1..=10 {
            feed.push(index, "o", 0, Record::ConfigApplied { version: 1 });
        }
        assert_eq!(feed.held_bytes(), 10 * FEED_RECORD_BYTES);
        feed.ack((4, 0));
        assert_eq!(feed.held_bytes(), 6 * FEED_RECORD_BYTES);
        assert_eq!(feed.records.front().map(|r| r.index), Some(5));
    }

    fn session(
        tenant: &str,
        agent: &str,
        running: bool,
        queued: i64,
        attempts: u32,
    ) -> SessionState {
        let mut s = SessionState {
            agent: agent.into(),
            tenant: Some(tenant.into()),
            ..Default::default()
        };
        if running {
            s.authority.holder = Some(crate::authority::Holder {
                name: "h".into(),
                node: 1,
                fence: 1,
                expires_ms: 0,
            });
        }
        s.authority.pending_inputs = (1..=queued).collect();
        s.authority.attempts = attempts;
        s
    }

    #[test]
    fn minute_report_counts_population_per_tenant() {
        let sessions = [
            session("o1", "a", true, 1, 2),
            session("o1", "a", true, 0, 1),
            session("o1", "b", false, 2, 0),
            session("o2", "c", true, 0, 1),
        ];
        let measured = NodeReport {
            minute_unix_ms: 60_000,
            at_unix_ms: 125_000,
            term: 4,
            leader: "n1".into(),
            nodes: 3,
            nodes_answering: 2,
            ..Default::default()
        };
        let mut feed = Feed::default();
        feed.report(9, sessions.iter(), 5, &measured);
        let record = &feed.records[0];
        assert_eq!(
            (record.index, record.org_id.as_str(), record.at_unix_ms),
            (9, "", 125_000)
        );
        let Record::Health {
            sessions,
            running_turns,
            queued,
            resumed_turns,
            forwarded,
            term,
            nodes_answering,
            orgs,
            ..
        } = &record.record
        else {
            panic!("expected a health record");
        };
        assert_eq!(
            (*sessions, *running_turns, *queued, *resumed_turns),
            (4, 3, 3, 1)
        );
        assert_eq!((*forwarded, *term, *nodes_answering), (5, 4, 2));
        let o1 = orgs.iter().find(|o| o.org_id == "o1").unwrap();
        assert_eq!(
            (o1.sessions, o1.running_turns, o1.queued, o1.agents_working),
            (3, 2, 3, 1),
            "two running sessions of one agent count one working agent"
        );
        assert_eq!(orgs.len(), 2);
    }
}

#[cfg(test)]
mod summary_branch_tests {
    use super::*;
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::events::{EventContext, TurnCompletedData};

    #[test]
    fn same_second_restore_branches_keep_distinct_counter_identity_at_protocol_four() {
        let id = SessionId::new();
        let mut event = Event::new(id, EventContext::default(), TurnCompletedData::default());
        event.sequence = Some(7);
        let prefix = 1_800_000_000u64 << 32;
        let mut first = SessionState {
            tenant: Some("org".into()),
            branch: prefix | 1,
            events: vec![event],
            ..Default::default()
        };
        crate::state::mutable_recovery::suspend(&mut first, false);
        let mut restored = first.clone();
        restored.branch = prefix | 2;
        crate::state::mutable_recovery::suspend(&mut restored, false);
        let mut event = Event::new(id, EventContext::default(), TurnCompletedData::default());
        event.sequence = Some(7);
        restored.events = vec![event];
        let mut feed = Feed::default();
        feed.turn_finished(10, &id.to_string(), &first, true);
        feed.turn_finished(11, &id.to_string(), &restored, true);
        let identities: Vec<_> = feed
            .records
            .iter()
            .map(|record| match &record.record {
                Record::Session {
                    session_version,
                    history_branch,
                    ..
                } => (*session_version, *history_branch),
                _ => panic!("summary expected"),
            })
            .collect();
        assert_eq!(
            identities[0].0, identities[1].0,
            "legacy summary version omits random branch bits"
        );
        assert_eq!(identities[0].1, Some(prefix | 1));
        assert_eq!(identities[1].1, Some(prefix | 2));
        let mut legacy = Feed::default();
        legacy.turn_finished(10, &id.to_string(), &first, false);
        assert!(
            serde_json::to_value(&legacy.records[0].record)
                .unwrap()
                .get("history_branch")
                .is_none(),
            "readable-four/active-three keeps its legacy wire shape"
        );
    }
    #[test]
    fn projection_refresh_uses_offloaded_terminal_without_new_counter_outcome() {
        let id = SessionId::new();
        let turn = everruns_contracts::typed_id::TurnId::new();
        let mut event = Event::new(
            id,
            EventContext::default(),
            TurnCompletedData {
                turn_id: turn,
                ..Default::default()
            },
        );
        event.sequence = Some(7);
        let at = event.ts.timestamp_millis();
        let mut state = SessionState {
            tenant: Some("org".into()),
            branch: 77,
            offloaded: 7,
            ..Default::default()
        };
        state.authority.terminal.insert(turn, event);
        crate::state::mutable_recovery::suspend(&mut state, false);
        let mut feed = Feed::default();
        feed.project_session(1, &id.to_string(), &state, true);
        assert!(
            matches!(&feed.records[0].record,Record::Session{last_turn,last_activity_unix_ms,projection_only:true,..} if last_turn=="completed" && *last_activity_unix_ms==at)
        );
        let mut legacy = Feed::default();
        legacy.project_session(1, &id.to_string(), &state, false);
        let wire = serde_json::to_value(&legacy.records[0].record).unwrap();
        assert!(wire.get("projection_only").is_none());
        assert!(wire.get("history_branch").is_none());
    }
}
