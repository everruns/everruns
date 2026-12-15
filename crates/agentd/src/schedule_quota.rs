//! Org schedule capacity is reserved atomically in the directory, not counted
//! independently at two session shards. Uncertain writes keep their reservation.

use crate::state::{Command, Response, ShardId, ShardState};
use everruns_contracts::typed_id::{EventId, ScheduleId, SessionId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const PROTOCOL: u32 = 4;
pub(crate) const MAX_CAP: usize = 10_000;
pub(crate) const PAGE: usize = 128;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryToken {
    pub incarnation: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub incarnation: u64,
    pub generation: u64,
    pub branch: u64,
    pub revision: u64,
}
impl Context {
    pub(crate) fn of(state: &crate::state::SessionState, incarnation: u64) -> Self {
        Self {
            incarnation: incarnation.max(1),
            generation: state.generation,
            branch: state.branch,
            revision: state.mutation_revision,
        }
    }
    pub(crate) fn same_history(&self, other: &Self) -> bool {
        self.incarnation == other.incarnation
            && self.generation == other.generation
            && self.branch == other.branch
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permit {
    pub org: String,
    pub session: SessionId,
    pub schedule: ScheduleId,
    pub request: EventId,
    pub context: Context,
    #[serde(default, skip_serializing_if = "zero_time")]
    pub reserved_at_ms: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bootstrap: bool,
}
impl Permit {
    pub(crate) fn key(&self) -> String {
        key(self.session, self.schedule)
    }
}
pub(crate) fn key(session: SessionId, schedule: ScheduleId) -> String {
    format!("{session}/{schedule}")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ledger {
    pub(crate) permits: BTreeMap<String, Permit>,
    #[serde(default)]
    pub(crate) revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DirectoryOp {
    Bootstrap {
        registry: RegistryToken,
        shards: Vec<ShardId>,
        config_revision: u64,
        existing: Vec<Permit>,
    },
    Reserve {
        permit: Permit,
    },
    Release {
        permit: Permit,
        fence: Option<Context>,
        deleted: bool,
    },
}

pub(crate) fn cap(config: &crate::control::OrgConfig) -> Result<usize, String> {
    use everruns_contracts::runtime::session_schedule::DEFAULT_MAX_SCHEDULES_PER_ORG;
    let value = &config.policy.limits["max_session_schedules_per_org"];
    let limit = if value.is_null() {
        DEFAULT_MAX_SCHEDULES_PER_ORG as u64
    } else {
        value
            .as_u64()
            .ok_or_else(|| "invalid trusted org schedule cap".to_owned())?
    };
    if limit > MAX_CAP as u64 {
        return Err(format!("trusted org schedule cap must be0..={MAX_CAP}"));
    }
    Ok(limit as usize)
}

pub(crate) fn increasing(action: &crate::platform::Op, state: &crate::state::SessionState) -> bool {
    use crate::platform::Op;
    match action {
        Op::CreateSchedule { schedule } => {
            schedule.enabled
                && schedule.deleted_at.is_none()
                && !state
                    .platform
                    .schedules
                    .contains_key(&schedule.id.to_string())
        }
        Op::UpdateSchedule { id, change } => {
            change.enabled == Some(true)
                && !change.deleted
                && state
                    .platform
                    .schedules
                    .get(&id.to_string())
                    .is_some_and(|s| !s.enabled && s.deleted_at.is_none())
        }
        _ => false,
    }
}

impl ShardState {
    pub(super) fn apply_schedule_directory(
        &mut self,
        org: String,
        operation: DirectoryOp,
        now_ms: i64,
    ) -> Response {
        let reject = |reason: String| Response::Rejected { reason };
        if org.is_empty() || org.len() > 256 {
            return reject("invalid schedule quota org".into());
        }
        if let DirectoryOp::Reserve { permit } = &operation
            && self.deleted.contains(&permit.session)
        {
            return Response::NotFound;
        }
        let registry = RegistryToken {
            incarnation: self.incarnation.max(1),
            revision: self.registry_revision,
        };
        let shard_ids: Vec<_> = self.shards.keys().copied().collect();
        let Some(config) = self.orgs.orgs.get_mut(&org) else {
            return Response::NotFound;
        };
        let limit = match cap(config) {
            Ok(n) => n,
            Err(e) => return reject(e),
        };
        match operation {
            DirectoryOp::Bootstrap {
                registry: expected,
                shards,
                config_revision,
                existing,
            } => {
                if config.schedule_quota.is_some() {
                    return Response::Duplicate;
                }
                if config.stopped()
                    || shard_ids.is_empty()
                    || expected != registry
                    || shards != shard_ids
                    || config_revision != config.credential_revision
                {
                    return reject(
                        "schedule quota registry/config changed; retry inventory".into(),
                    );
                }
                if existing.len() > limit || crate::payload::encoded_len(&existing) > 4 << 20 {
                    return reject("existing active schedules exceed trusted org cap; cancel schedules before initializing quota".into());
                }
                let mut permits = BTreeMap::new();
                for permit in existing {
                    if permit.org != org
                        || !permit.bootstrap
                        || permits.insert(permit.key(), permit).is_some()
                    {
                        return reject("invalid duplicate bootstrap permit".into());
                    }
                }
                config.schedule_quota = Some(Ledger {
                    permits,
                    revision: 1,
                });
                Response::Ok
            }
            DirectoryOp::Reserve { mut permit } => {
                if config.stopped() || permit.org != org {
                    return reject("schedule org is stopped or mismatched".into());
                }
                let Some(ledger) = config.schedule_quota.as_mut() else {
                    return reject("initialize schedule quota before admission".into());
                };
                if let Some(existing) = ledger.permits.get(&permit.key()) {
                    return if *existing == permit || existing.context == permit.context {
                        Response::Value {
                            value: serde_json::json!(existing),
                        }
                    } else {
                        reject("schedule identity already has an unresolved reservation".into())
                    };
                }
                if ledger.permits.len() >= limit {
                    return reject(format!(
                        "Maximum {limit} active schedules per org reached; cancel an existing schedule first"
                    ));
                }
                let Some(next) = ledger.revision.checked_add(1) else {
                    return reject("quota ledger revision exhausted".into());
                };
                ledger.revision = next;
                permit.reserved_at_ms = now_ms;
                permit.bootstrap = false;
                ledger.permits.insert(permit.key(), permit.clone());
                Response::Value {
                    value: serde_json::json!(permit),
                }
            }
            DirectoryOp::Release {
                permit,
                fence,
                deleted,
            } => {
                let Some(ledger) = config.schedule_quota.as_mut() else {
                    return Response::NotFound;
                };
                let Some(current) = ledger.permits.get(&permit.key()) else {
                    return Response::Duplicate;
                };
                if current != &permit {
                    return reject("reservation changed before release".into());
                }
                // The private coordinator supplies a committed session fence,
                // or verifies every registered replica's permanent deletion.
                if permit.org != org
                    || !(deleted && self.deleted.contains(&permit.session)
                        || fence.is_some_and(|fence| {
                            !fence.same_history(&permit.context)
                                || fence.revision > permit.context.revision
                        }))
                {
                    return reject("reservation release lacks a causal fence".into());
                }
                let Some(next) = ledger.revision.checked_add(1) else {
                    return reject("quota ledger revision exhausted".into());
                };
                ledger.revision = next;
                ledger.permits.remove(&permit.key());
                Response::Ok
            }
        }
    }

    pub(super) fn guard_schedule_quota(&self, command: &Command) -> Option<Response> {
        // A recovery marker is a fence even before the rolling-upgrade
        // ratchet. It must never be bypassed through the legacy enable path.
        if let Command::Platform {
            session, action, ..
        } = command
            && let Some(state) = self.sessions.get(session)
            && !state.platform.quota_reauthorization_required.is_empty()
            && increasing(action, state)
        {
            return Some(Response::Rejected {
                reason: "restored schedules await protocol4 directory reauthorization".into(),
            });
        }
        if let Command::Platform {
            session,
            action: crate::platform::Op::TriggerSchedule { id },
            ..
        } = command
            && self.sessions.get(session).is_some_and(|state| {
                state
                    .platform
                    .quota_reauthorization_required
                    .contains_key(&id.to_string())
            })
        {
            return Some(Response::Rejected {
                reason: "restored schedule awaits directory reauthorization".into(),
            });
        }
        if self.active_protocol_version() < PROTOCOL {
            return None;
        }
        let refused = || {
            Some(Response::Rejected {
                reason: "org schedules require authoritative quota admission".into(),
            })
        };
        match command {
            Command::Platform {session,action,..} => {
                if self.sessions.get(session).is_some_and(|s|s.tenant.is_some() && increasing(action,s)) {return refused();}
            }
            Command::Revert {session,image,..} => {
                if self.sessions.get(session).is_some_and(|s|s.tenant.is_some()) && image.platform.active()>0 {return refused();}
            }
            Command::ImportFork {image,..} if image.tenant.is_some() && image.platform.active()>0 => return refused(),
            Command::Assign {session,..} => {
                if self.sessions.get(session).is_some_and(|s|s.tenant.is_none() && s.platform.active()>0) {return refused();}
            }
            Command::RegisterShard {shard,..} if !self.shards.contains_key(shard)
                && self.orgs.orgs.values().any(|config|config.schedule_quota.is_some()) => return Some(Response::Rejected {
                    reason:"new shards must finalize protocol4 and prove no preexisting metered schedules before quota-safe registration".into()}),
            _=>{}
        }
        None
    }
}

#[cfg(test)]
#[path = "schedule_quota_tests.rs"]
mod tests;

pub(crate) fn zero(value: &u64) -> bool {
    *value == 0
}
impl ShardState {
    pub(super) fn advance_registry_revision(&mut self) -> bool {
        if self.active_protocol_version() < PROTOCOL {
            return true;
        }
        let Some(next) = self.registry_revision.checked_add(1) else {
            return false;
        };
        self.registry_revision = next;
        true
    }
    pub(super) fn apply_quota_registry(
        &mut self,
        shard: ShardId,
        members: Vec<(crate::types::NodeId, String)>,
        active_protocol: u32,
        empty_metered_schedules: bool,
    ) -> Response {
        if active_protocol < PROTOCOL
            || crate::protocol::ensure_supported(active_protocol).is_err()
            || members.is_empty()
            || members.len() > 64
            || members.iter().any(|(_, address)| address.len() > 512)
            || !self.shards.contains_key(&shard) && self.shards.len() >= 1024
            || self.retired.contains(&shard)
            || !self.shards.contains_key(&shard) && !empty_metered_schedules
        {
            return Response::Rejected {
                reason: "quota-safe registration requires protocol4 and an empty new shard".into(),
            };
        }
        let members = members.into_iter().collect();
        if self.shards.get(&shard) == Some(&members) {
            return Response::Duplicate;
        }
        if !self.advance_registry_revision() {
            return Response::Rejected {
                reason: "registry revision exhausted".into(),
            };
        }
        self.shards.insert(shard, members);
        Response::Ok
    }
}

fn zero_time(value: &i64) -> bool {
    *value == 0
}

/// Rebuilding an old image cannot revive capacity already released in the
/// surviving directory. Keep work pending until a fresh atomic reservation.
pub(crate) fn suspend_restored(state: &mut crate::state::SessionState) {
    if state.tenant.is_none() {
        return;
    }
    for (key, schedule) in &mut state.platform.schedules {
        if schedule.enabled && schedule.deleted_at.is_none() {
            state
                .platform
                .quota_reauthorization_required
                .insert(key.clone(), schedule.id);
            schedule.enabled = false;
            schedule.stop_reason = Some("quota_reauthorization_required".into());
        }
    }
}
