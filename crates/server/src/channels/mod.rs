//! Channel-specific plumbing that is not a domain record or an HTTP-agnostic
//! domain service. One child module per external channel.
//!
//! Decision: a channel's delivery, actions, provisioning and its inbound HTTP
//! handlers live together under its module, so the whole integration reads
//! from one tree. Domain records and storage for channels stay in `domains/`,
//! `records/` and `storage/`.

pub mod a2a;
pub mod ag_ui;
pub mod channel_auth;
pub mod channel_rate_limit;
pub mod discord;
pub mod email;
pub mod fcp;
pub mod host;
pub mod poppy;
pub mod slack;
pub(crate) mod socket_transport;
pub mod voice;

/// Start provider sockets alongside the shared host. Keep their lifecycle
/// composition with channel plumbing rather than growing the app builder.
pub fn spawn_gateways(
    supervisor: &mut crate::background::supervised_task::TaskSupervisor,
    state: slack::events::SlackState,
) {
    slack::socket_mode::spawn(supervisor, state.clone());
    if let Some(channels) = state.channels {
        discord::spawn(supervisor, state.db, state.encryption, channels);
    }
}
