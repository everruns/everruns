//! Every command variant declares its minimum write protocol. This match is
//! exhaustive so a new variant cannot be emitted without an explicit gate.

use super::{Command, Response, ShardState};
use crate::types::NodeId;

impl ShardState {
    pub(super) fn apply_protocol_bump(&mut self, version: u32, members: Vec<NodeId>) -> Response {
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
        self.active_protocol_version = version;
        Response::Ok
    }
}

impl Command {
    pub fn minimum_write_protocol(&self) -> u32 {
        match self {
            Self::BumpProtocol { .. } => 2,
            // Unloading a workspace list: a replica of an older build would
            // read the header without its entries as an empty workspace.
            Self::FilesStored { .. } => 3,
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
