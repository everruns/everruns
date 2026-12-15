//! Every inner command updates the index before a later coalesced command
//! can observe it. Ordinary event traffic on unscheduled sessions does no work.
use super::{Change, Command, Response, ShardState};
impl ShardState {
    fn schedule_inventory_command(&self, command: &Command) -> (bool, bool) {
        use crate::platform::Op;
        use everruns_core::events::EventData;
        match command {
            Command::Platform { action, .. } => match action {
                Op::CreateSchedule { .. }
                | Op::UpdateSchedule { .. }
                | Op::FireSchedule { .. }
                | Op::TriggerSchedule { .. } => (true, true),
                Op::Call(_)
                | Op::ChannelDelivery { .. }
                | Op::Task(_)
                | Op::Record { .. }
                | Op::ClaimApproval { .. }
                | Op::Storage(_)
                | Op::Records(_)
                | Op::Subagent { .. }
                | Op::Sender { .. }
                | Op::Agent { .. } => (false, false),
            },
            Command::Append {
                session, request, ..
            } => (
                self.schedule_inventory.contains(*session)
                    && matches!(&request.data, EventData::LlmGeneration(_)),
                true,
            ),
            Command::AppendBatch {
                session, entries, ..
            } => (
                self.schedule_inventory.contains(*session)
                    && entries
                        .iter()
                        .any(|entry| matches!(&entry.request.data, EventData::LlmGeneration(_))),
                true,
            ),
            Command::Assign { .. }
            | Command::Import { .. }
            | Command::ImportFork { .. }
            | Command::Revert { .. }
            | Command::ScheduleAdmission { .. }
            | Command::ScheduleRestore { .. }
            | Command::Forward { .. }
            | Command::Drop { .. }
            | Command::DeleteSession { .. } => (true, false),
            Command::CompleteMutableRecovery { .. } | Command::EnableMutableProjection { .. } => {
                (true, false)
            }
            Command::Activate { .. }
            | Command::Admin { .. }
            | Command::Adopt { .. }
            | Command::AdoptDeleted { .. }
            | Command::Allowance { .. }
            | Command::AssignSlot { .. }
            | Command::Batch { .. }
            | Command::BumpProtocol { .. }
            | Command::Chain { .. }
            | Command::Claim { .. }
            | Command::Config { .. }
            | Command::CopyForkCredentials { .. }
            | Command::DeleteDirectory { .. }
            | Command::DeleteHistoryPart { .. }
            | Command::DeletePrepare { .. }
            | Command::DeleteScopedRecords { .. }
            | Command::DrainShard { .. }
            | Command::DropSlot { .. }
            | Command::FeedAcked { .. }
            | Command::FeedCustodyReady { .. }
            | Command::Files { .. }
            | Command::FilesStored { .. }
            | Command::FinishFork { .. }
            | Command::Freeze { .. }
            | Command::Grant { .. }
            | Command::Group { .. }
            | Command::Host { .. }
            | Command::Importing { .. }
            | Command::Locate { .. }
            | Command::Part { .. }
            | Command::PatchSession { .. }
            | Command::Place { .. }
            | Command::Progress { .. }
            | Command::Redefine { .. }
            | Command::RegisterQuotaShard { .. }
            | Command::RegisterShard { .. }
            | Command::Release { .. }
            | Command::Renew { .. }
            | Command::Report { .. }
            | Command::Reserve { .. }
            | Command::RetireShard { .. }
            | Command::RevertPrepare { .. }
            | Command::Revoke { .. }
            | Command::ScheduleFence { .. }
            | Command::ScheduleQuota { .. }
            | Command::SealSlot { .. }
            | Command::Secret { .. }
            | Command::SpendHold { .. }
            | Command::SqlDb { .. }
            | Command::Stored { .. }
            | Command::Taps { .. }
            | Command::Tenant { .. }
            | Command::Thaw { .. }
            | Command::Write { .. } => (false, false),
        }
    }
    pub(super) fn apply_command(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> Response {
        let (candidate, logical) = self.schedule_inventory_command(&command);
        let cancellation = matches!(&command,Command::Platform {action:crate::platform::Op::UpdateSchedule {change,..},..}
            if change.deleted || change.enabled==Some(false));
        let clear_pending = match &command {
            Command::Platform {
                session,
                action: crate::platform::Op::UpdateSchedule { id, change },
                ..
            } if change.deleted || change.enabled == Some(false) => Some((*session, *id)),
            Command::ScheduleAdmission {
                session, permit, ..
            } => Some((*session, permit.schedule)),
            _ => None,
        };
        let start = changes.len();
        let response = self.apply_inner(command, changes);
        if matches!(&response, Response::Value { .. })
            && let Some((session, schedule)) = clear_pending
            && let Some(state) = self.sessions.get_mut(&session)
        {
            state
                .platform
                .quota_reauthorization_required
                .remove(&schedule.to_string());
        }
        if !candidate {
            return response;
        }
        let versioned = self.active_protocol_version() >= crate::schedule_quota::PROTOCOL;
        let sessions: std::collections::BTreeSet<_> = changes
            .iter()
            .skip(start)
            .map(|change| change.session().uuid())
            .collect();
        for key in sessions {
            let id = super::SessionId::from_uuid(key);
            let changed = self
                .schedule_inventory
                .replace(id, self.sessions.get(&id), versioned);
            if (changed || cancellation && matches!(&response, Response::Value { .. }))
                && logical
                && versioned
                && let Some(state) = self.sessions.get_mut(&id)
            {
                // No wrap: exhausted sessions cannot admit another schedule.
                // An old reservation remains conservative until a fence or delete.
                let _ = state.advance_mutation_revision();
            }
        }
        response
    }
}
