//! Fork CAS counts all directory credential mutators, independently of CP versions.

use super::{Command, Response, ShardState};

impl Command {
    /// Exhaustive so new directory mutations cannot silently bypass fork CAS.
    fn credential_org(&self) -> Option<&str> {
        match self {
            Self::Config { org, .. }
            | Self::CopyForkCredentials { org, .. }
            | Self::DeleteScopedRecords { org, .. } => Some(org),
            Self::Secret { org, request, .. } => match request {
                crate::secrets::SecretOp::Refreshed { .. } => Some(org),
                crate::secrets::SecretOp::Lease { .. } => None,
            },
            Self::Admin { org, command, .. } => match command {
                crate::control::AdminCommand::Enable(_)
                | crate::control::AdminCommand::State(_)
                | crate::control::AdminCommand::Delete(_) => Some(org),
                crate::control::AdminCommand::Export(_)
                | crate::control::AdminCommand::Progress(_)
                | crate::control::AdminCommand::ClearLeftovers(_) => None,
            },
            Self::CompleteMutableRecovery { .. }
            | Self::EnableMutableProjection { .. }
            | Self::ScheduleQuota { .. }
            | Self::ScheduleAdmission { .. }
            | Self::ScheduleFence { .. }
            | Self::ScheduleRestore { .. }
            | Self::RegisterQuotaShard { .. }
            | Self::Activate { .. }
            | Self::Adopt { .. }
            | Self::AdoptDeleted { .. }
            | Self::Allowance { .. }
            | Self::Append { .. }
            | Self::AppendBatch { .. }
            | Self::Assign { .. }
            | Self::AssignSlot { .. }
            | Self::Batch { .. }
            | Self::BumpProtocol { .. }
            | Self::Chain { .. }
            | Self::Claim { .. }
            | Self::DeleteDirectory { .. }
            | Self::DeleteHistoryPart { .. }
            | Self::DeletePrepare { .. }
            | Self::DeleteSession { .. }
            | Self::DrainShard { .. }
            | Self::Drop { .. }
            | Self::DropSlot { .. }
            | Self::FeedCustodyReady { .. }
            | Self::RevertPrepare { .. }
            | Self::FeedAcked { .. }
            | Self::Files { .. }
            | Self::FilesStored { .. }
            | Self::FinishFork { .. }
            | Self::Forward { .. }
            | Self::Freeze { .. }
            | Self::Group { .. }
            | Self::Grant { .. }
            | Self::Host { .. }
            | Self::Import { .. }
            | Self::ImportFork { .. }
            | Self::Importing { .. }
            | Self::Locate { .. }
            | Self::Part { .. }
            | Self::PatchSession { .. }
            | Self::Place { .. }
            | Self::Platform { .. }
            | Self::Progress { .. }
            | Self::Redefine { .. }
            | Self::RegisterShard { .. }
            | Self::Release { .. }
            | Self::Renew { .. }
            | Self::Report { .. }
            | Self::Reserve { .. }
            | Self::RetireShard { .. }
            | Self::Revert { .. }
            | Self::Revoke { .. }
            | Self::SealSlot { .. }
            | Self::SpendHold { .. }
            | Self::SqlDb { .. }
            | Self::Stored { .. }
            | Self::Taps { .. }
            | Self::Tenant { .. }
            | Self::Thaw { .. }
            | Self::Write { .. } => None,
        }
    }
}

impl ShardState {
    pub(super) fn guard_command(&mut self, command: &Command) -> Option<Response> {
        if command
            .session_id()
            .is_some_and(|id| self.deleted.contains(&id))
        {
            return Some(Response::NotFound);
        }
        if command.adds_deleted_scoped_record(&self.deleted) {
            return Some(Response::Rejected {
                reason: "cannot configure credentials for a deleted session".into(),
            });
        }
        if self.active_protocol_version() < crate::session::fork::PROTOCOL {
            return None;
        }
        let org = command.credential_org()?;
        let config = self.orgs.orgs.get_mut(org)?;
        let Some(next) = config.credential_revision.checked_add(1) else {
            return Some(Response::Rejected {
                reason: "credential revision exhausted".into(),
            });
        };
        // Advance conservatively before dispatch, including retries/rejections.
        // Lease, allowance and progress traffic cannot starve capture; every
        // credential/config/key mutation does advance this same-org counter.
        config.credential_revision = next;
        None
    }
}
