//! Every command variant declares its minimum write protocol. This match is
//! exhaustive so a new variant cannot be emitted without an explicit gate.

use super::{Command, Response, ShardState};
use crate::types::NodeId;

impl ShardState {
    pub(super) fn apply_protocol_bump(
        &mut self,
        version: u32,
        members: Vec<NodeId>,
        changes: &mut Vec<super::Change>,
    ) -> Response {
        let mut current: Vec<_> = self.membership.nodes().map(|(id, _)| *id).collect();
        current.sort_unstable();
        if members != current
            || version != self.active_protocol_version() + 1
            || crate::protocol::ensure_supported(version).is_err()
        {
            return Response::Rejected {
                reason: "protocol ratchet precondition changed".into(),
            };
        }
        if version == 4
            && self.feed.records.iter().any(|record| {
                matches!(
                    &record.record,
                    crate::dp::Record::Events {
                        history_branch: None,
                        ..
                    }
                )
            })
        {
            return Response::Rejected { reason:
                "legacy event pointers must drain before finalizing protocol 4; pause new work and retry finalization".into() };
        }
        if version == 4
            && self.sessions.values().any(|state| {
                state
                    .platform
                    .quota_reauthorization_required
                    .iter()
                    .any(|(key, id)| {
                        state.tenant.is_none()
                            || state.platform.schedules.get(key).is_none_or(|schedule| {
                                schedule.id != *id
                                    || schedule.enabled
                                    || schedule.deleted_at.is_some()
                            })
                    })
            })
        {
            return Response::Rejected {reason:"restored schedule recovery fence is inconsistent; repair before protocol4 finalization".into()};
        }
        self.active_protocol_version = version;
        if version == 4 {
            for (&id, state) in &mut self.sessions {
                if crate::state::mutable_recovery::bootstrap(state) {
                    changes.push(super::Change::Session(id));
                }
            }
            self.schedule_inventory.rebuild(&self.sessions);
        }
        Response::Ok
    }
}

impl Command {
    pub fn minimum_write_protocol(&self) -> u32 {
        match self {
            Self::ScheduleQuota { .. }
            | Self::ScheduleAdmission { .. }
            | Self::ScheduleFence { .. }
            | Self::RegisterQuotaShard { .. } => 4,
            Self::BumpProtocol { .. } => 2,
            Self::Platform {
                action:
                    crate::platform::Op::Records(crate::session_records::RecordOp::RetireRetained {
                        ..
                    }),
                ..
            } => 5,
            Self::Claim {
                injected_runtime: true,
                ..
            } => 5,
            Self::Host {
                definition: Some(definition),
                ..
            }
            | Self::Redefine { definition, .. }
                if crate::runtime::services::required(definition) =>
            {
                5
            }
            Self::Import { image, .. }
            | Self::Revert { image, .. }
            | Self::ImportFork { image, .. }
            | Self::ScheduleRestore { image, .. }
                if crate::runtime::services::required_at_claim(image) =>
            {
                5
            }
            Self::Config { update, .. }
                if update.changes.iter().any(|change| {
                    change.get("kind").and_then(serde_json::Value::as_str) == Some("RuntimePolicy")
                        || change
                            .get("package")
                            .is_some_and(crate::runtime::services::required)
                }) =>
            {
                5
            }

            Self::ScheduleRestore { .. }
            | Self::CompleteMutableRecovery { .. }
            | Self::EnableMutableProjection { .. }
            | Self::AppendBatch { .. }
            | Self::FeedCustodyReady { .. }
            | Self::RevertPrepare { .. } => 4,
            Self::Platform {
                action: crate::platform::Op::ChannelDelivery { .. },
                ..
            } => 4,
            Self::ImportFork { .. }
            | Self::FinishFork { .. }
            | Self::CopyForkCredentials { .. } => crate::session::fork::PROTOCOL,
            Self::Import { image, .. } | Self::Revert { image, .. }
                if image
                    .authority
                    .records
                    .contains_key(crate::state::mutable_recovery::KEY)
                    || !image.platform.quota_reauthorization_required.is_empty()
                    || image.platform.channel_delivery
                    || image.mutable_projection
                    || image.mutable_catalog_size.is_some()
                    || image.mutable_baseline_revision > 0
                    || image.mutation_revision > 0
                    || image.revert_pending.is_some()
                    || image.state_revision > 0
                    || image
                        .authority
                        .records
                        .contains_key(crate::session::fork::RECEIPT) =>
            {
                crate::session::fork::PROTOCOL
            }
            // Unloading a workspace list: a replica of an older build would
            // read the header without its entries as an empty workspace.
            Self::FilesStored { .. } => 3,
            Self::Group {
                change: crate::group::GroupOp::Transfer { .. },
                ..
            } => 4,
            // Schedule trigger marks: an older voter cannot decode them.
            Self::Group {
                change: crate::group::GroupOp::Triggers { .. },
                ..
            } => crate::triggers::PROTOCOL,
            // An older voter would keep a plain yes where a person chose what
            // and for how long.
            Self::Host { command, .. } if command.needs_permission_support() => 6,
            Self::DeleteDirectory { .. }
            | Self::DeleteSession { .. }
            | Self::AdoptDeleted { .. }
            | Self::DeletePrepare { .. }
            | Self::DeleteHistoryPart { .. }
            | Self::PatchSession { .. }
            | Self::DeleteScopedRecords { .. } => 4,
            Self::Batch { commands } | Self::Chain { commands } => commands
                .iter()
                .map(Self::minimum_write_protocol)
                .max()
                .unwrap_or(1),
            Self::Host { .. }
            | Self::Assign { .. }
            | Self::Tenant { .. }
            | Self::Redefine { .. }
            | Self::Importing { .. }
            | Self::Grant { .. }
            | Self::Allowance { .. }
            | Self::Config { .. }
            | Self::Admin { .. }
            | Self::Group { .. }
            | Self::Secret { .. }
            | Self::FeedAcked { .. }
            | Self::Taps { .. }
            | Self::Report { .. }
            | Self::Reserve { .. }
            | Self::SpendHold { .. }
            | Self::Claim { .. }
            | Self::Renew { .. }
            | Self::Progress { .. }
            | Self::Release { .. }
            | Self::Append { .. }
            | Self::Write { .. }
            | Self::Files { .. }
            | Self::SqlDb { .. }
            | Self::Platform { .. }
            | Self::Place { .. }
            | Self::Locate { .. }
            | Self::RegisterShard { .. }
            | Self::DrainShard { .. }
            | Self::RetireShard { .. }
            | Self::Freeze { .. }
            | Self::Revoke { .. }
            | Self::Revert { .. }
            | Self::Thaw { .. }
            | Self::Import { .. }
            | Self::Activate { .. }
            | Self::Forward { .. }
            | Self::Drop { .. }
            | Self::AssignSlot { .. }
            | Self::SealSlot { .. }
            | Self::Adopt { .. }
            | Self::DropSlot { .. }
            | Self::Stored { .. }
            | Self::Part { .. } => 1,
        }
    }

    pub fn requires_protocol_finalize(&self) -> bool {
        match self {
            Self::BumpProtocol { .. } => true,
            Self::Batch { commands } | Self::Chain { commands } => {
                commands.iter().any(Self::requires_protocol_finalize)
            }
            _ => false,
        }
    }
}
