//! Timestamp commands when they reach the shard leader, before the Raft batcher.

use super::Command;
use crate::platform::Op;

impl Command {
    /// Replace a caller's clock with the accepting leader's clock. A forwarded
    /// proposal is stamped by the destination leader; replicas still apply the
    /// timestamp from the log and never consult their own clocks during apply.
    pub(crate) fn at_leader_time(mut self, at_ms: i64) -> Self {
        self.stamp_leader_time(at_ms);
        self
    }

    fn stamp_leader_time(&mut self, at_ms: i64) {
        match self {
            Command::Batch { commands } | Command::Chain { commands } => {
                for command in commands {
                    command.stamp_leader_time(at_ms);
                }
            }
            // The shard leader's own scheduler chooses this time when it
            // discovers due work. Keep that time for schedule attribution;
            // it is not a caller-supplied lease or fence decision.
            Command::Platform {
                action: Op::FireSchedule { .. },
                ..
            } => {}
            Command::CompleteMutableRecovery { now_ms, .. }
            | Command::EnableMutableProjection { now_ms, .. }
            | Command::ScheduleQuota { now_ms, .. }
            | Command::ScheduleAdmission { now_ms, .. }
            | Command::ScheduleRestore { now_ms, .. }
            | Command::Host { now_ms, .. }
            | Command::DeleteHistoryPart { now_ms, .. }
            | Command::DeleteSession { now_ms, .. }
            | Command::PatchSession { now_ms, .. }
            | Command::Config { now_ms, .. }
            | Command::Admin { now_ms, .. }
            | Command::Group { now_ms, .. }
            | Command::Secret { now_ms, .. }
            | Command::Reserve { now_ms, .. }
            | Command::Claim { now_ms, .. }
            | Command::Renew { now_ms, .. }
            | Command::Progress { now_ms, .. }
            | Command::Release { now_ms, .. }
            | Command::Append { now_ms, .. }
            | Command::AppendBatch { now_ms, .. }
            | Command::Write { now_ms, .. }
            | Command::Files { now_ms, .. }
            | Command::SqlDb { now_ms, .. }
            | Command::Platform { now_ms, .. }
            | Command::Revoke { now_ms, .. }
            | Command::Revert { now_ms, .. }
            | Command::Part { at_ms: now_ms, .. } => *now_ms = at_ms,
            _ => {}
        }
    }
}

impl Command {
    /// Proposal time, or the newest time in a batch or chain.
    pub fn time(&self) -> Option<i64> {
        match self {
            Command::Batch { commands } | Command::Chain { commands } => {
                commands.iter().filter_map(Command::time).max()
            }
            Command::CompleteMutableRecovery { now_ms, .. }
            | Command::EnableMutableProjection { now_ms, .. }
            | Command::ScheduleQuota { now_ms, .. }
            | Command::ScheduleAdmission { now_ms, .. }
            | Command::ScheduleRestore { now_ms, .. }
            | Command::Host { now_ms, .. }
            | Command::DeleteHistoryPart { now_ms, .. }
            | Command::DeleteSession { now_ms, .. }
            | Command::PatchSession { now_ms, .. }
            | Command::Config { now_ms, .. }
            | Command::Admin { now_ms, .. }
            | Command::Group { now_ms, .. }
            | Command::Secret { now_ms, .. }
            | Command::Reserve { now_ms, .. }
            | Command::Claim { now_ms, .. }
            | Command::Renew { now_ms, .. }
            | Command::Progress { now_ms, .. }
            | Command::Release { now_ms, .. }
            | Command::Append { now_ms, .. }
            | Command::AppendBatch { now_ms, .. }
            | Command::Write { now_ms, .. }
            | Command::Files { now_ms, .. }
            | Command::SqlDb { now_ms, .. }
            | Command::Platform { now_ms, .. }
            | Command::Revoke { now_ms, .. }
            | Command::Revert { now_ms, .. }
            | Command::Part { at_ms: now_ms, .. } => Some(*now_ms),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::typed_id::{EventId, ScheduleId, SessionId};

    #[test]
    fn leader_stamps_nested_lease_commands_without_changing_their_identity() {
        let session = SessionId::new();
        let claim_id = EventId::new();
        let command = Command::Chain {
            commands: vec![Command::Claim {
                session,
                holder: "executor".into(),
                node: 1,
                ttl_ms: 100,
                now_ms: i64::MAX,
                claim_id: Some(claim_id),
                injected_runtime: false,
            }],
        };
        let stamped = command.at_leader_time(42);
        let Command::Chain { commands } = stamped else {
            panic!("expected chain")
        };
        let Command::Claim {
            session: actual_session,
            now_ms,
            claim_id: actual_id,
            ..
        } = &commands[0]
        else {
            panic!("expected claim")
        };
        assert_eq!(*actual_session, session);
        assert_eq!(*now_ms, 42);
        assert_eq!(*actual_id, Some(claim_id));
    }

    #[test]
    fn a_future_dated_executor_cannot_expire_the_current_holder() {
        use crate::state::{Response, SessionState, ShardState};

        let session = SessionId::new();
        let mut owned = SessionState::default();
        owned.authority.binding = Some(everruns::hosting::SessionBinding {
            framework: 1,
            behavior: everruns::hosting::AgentBuild::new("agent", "build-1"),
            harness: None,
            environment: None,
            metadata: serde_json::Value::Null,
        });
        owned.authority.runnable = true;
        let mut shard = ShardState::default();
        shard.sessions.insert(session, owned);
        let mut changes = Vec::new();
        let claim = |holder: &str, caller_ms| Command::Claim {
            session,
            holder: holder.into(),
            node: 1,
            ttl_ms: 1_000,
            now_ms: caller_ms,
            claim_id: Some(EventId::new()),
            injected_runtime: false,
        };
        assert!(matches!(
            shard.apply(claim("owner", 0).at_leader_time(100), &mut changes),
            Response::Value { value } if !value.is_null()
        ));
        assert!(matches!(
            shard.apply(claim("skewed", i64::MAX).at_leader_time(101), &mut changes),
            Response::Value { value } if value.is_null()
        ));
        let Some(holder) = shard.sessions[&session].authority.holder.as_ref() else {
            panic!("first holder should remain active")
        };
        assert_eq!(holder.name, "owner");
        assert_eq!(holder.expires_ms, 1_100);
    }

    #[test]
    fn leader_scheduler_keeps_its_discovery_time() {
        let command = Command::Platform {
            session: SessionId::new(),
            action: Op::FireSchedule {
                id: ScheduleId::new(),
                due_ms: 10,
            },
            now_ms: 11,
            seed: EventId::new(),
        };
        let Command::Platform { now_ms, .. } = command.at_leader_time(42) else {
            panic!("expected platform command")
        };
        assert_eq!(now_ms, 11);
    }
}
