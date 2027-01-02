//! The connected client: one link per protocol version behind one interface.
//!
//! Decision: the session core speaks protocol v1 types and the link decides
//! what reaches the wire. A v1 link sends them as they are; a v2 link
//! translates each one (see `v2::Link`), so both protocols share one runtime
//! path instead of two copies of the turn loop.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use agent_client_protocol::Client;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{AuthStatusResponse, AuthStatusUpdateNotification};
use everruns_core::events::Event;

use super::protocol::{self, SessionNotification, SessionUpdate, StopReason};
use super::server::Server;

#[derive(Clone)]
pub(super) enum PeerLink {
    V1(ConnectionTo<Client>),
    #[cfg(feature = "acp-v2")]
    V2(Arc<super::v2::Link>),
}

/// A link plus the ids of synthetic command tool calls.
pub(super) struct Peer {
    pub(super) link: PeerLink,
    next_id: Arc<AtomicI64>,
}

impl Peer {
    pub(super) fn new(link: PeerLink, next_id: Arc<AtomicI64>) -> Self {
        Self { link, next_id }
    }

    pub(super) fn next_call_id(&self) -> String {
        format!("command_{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    pub(super) fn session_update(&self, session_id: &str, update: SessionUpdate) {
        match &self.link {
            PeerLink::V1(connection) => {
                let notification = SessionNotification::new(session_id.to_string(), update);
                if let Err(error) = connection.send_notification(notification) {
                    tracing::warn!(error = %error.with_causes(), "acp: failed to send session update");
                }
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.session_update(session_id, update),
        }
    }

    /// Who is signed in changed.
    pub(super) fn auth_status(&self, status: &AuthStatusResponse) {
        match &self.link {
            PeerLink::V1(connection) => {
                let update = AuthStatusUpdateNotification::new(status.state.clone())
                    .accounts(status.accounts.clone());
                if let Err(error) = connection.send_notification(update) {
                    tracing::warn!(error = %error.with_causes(), "acp: failed to send auth status");
                }
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.auth_status(status),
        }
    }

    pub(super) fn say(&self, session_id: &str, text: impl Into<String>) {
        self.session_update(
            session_id,
            SessionUpdate::AgentMessageChunk(protocol::text_chunk(text)),
        );
    }

    /// Whether shell output already travels as a terminal of its own.
    pub(super) fn shows_terminals(&self) -> bool {
        !matches!(self.link, PeerLink::V1(_))
    }

    pub(super) fn before_event(&self, session_id: &str, event: &Event) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = (session_id, event);
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.before_event(session_id, event),
        }
    }

    pub(super) fn after_event(&self, session_id: &str, event: &Event) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = (session_id, event);
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.after_event(session_id, event),
        }
    }

    /// Work began for this session: a client prompt or a wake. v1 has no
    /// session state, so only v2 reports it.
    pub(super) async fn work_started(&self, session_id: &str) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = session_id;
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.work_started(session_id).await,
        }
    }

    /// Work ended; v2 reports `idle` once nothing else is queued.
    pub(super) async fn work_finished(&self, session_id: &str, stop: StopReason) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = (session_id, stop);
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.work_finished(session_id, stop).await,
        }
    }

    /// The error the next `idle` carries. v1 has no field for it: the chat
    /// message says why.
    pub(super) fn failed(&self, session_id: &str, error: String) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = (session_id, error);
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.failed(session_id, error),
        }
    }

    /// A background task finished. v2 lists running background work on its
    /// state updates; v1 has nowhere to put it.
    pub(super) async fn background_changed(&self, session_id: &str) {
        match &self.link {
            PeerLink::V1(_) => {
                let _ = session_id;
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.background_changed(session_id).await,
        }
    }
}

/// The client of one open session, for a host that wants to tell it something.
#[derive(Clone)]
pub struct ClientHandle {
    pub(super) server: Arc<Server>,
    pub(super) peer: Arc<Peer>,
    pub(super) session_id: String,
}

impl ClientHandle {
    /// Send a plan when negotiated, falling back to ordinary chat text.
    pub fn plan(&self, markdown: &str) {
        use agent_client_protocol::v1::schema::{PlanUpdate, PlanUpdateContent};
        if self.server.features.lock().unwrap().plans {
            self.update(SessionUpdate::PlanUpdate(PlanUpdate::new(
                PlanUpdateContent::markdown("design", markdown),
            )));
        } else {
            self.say(markdown.to_string());
        }
    }

    /// Send a chat message.
    pub fn say(&self, text: impl Into<String>) {
        self.peer.say(&self.session_id, text);
    }

    /// Send any session update, written for protocol v1. A v2 client receives
    /// its v2 form.
    pub fn update(&self, update: SessionUpdate) {
        self.peer.session_update(&self.session_id, update);
    }

    /// A tool call id no other call of this connection uses.
    pub fn next_call_id(&self) -> String {
        self.peer.next_call_id()
    }

    /// Send every open session its current settings, after a change that
    /// reaches all of them.
    pub async fn refresh_config_options(&self) {
        for session in self.server.sessions() {
            super::server::emit_config_options(&self.peer, &session).await;
        }
    }

    /// Report a sign-in the host ran itself to every open session, as the
    /// protocol's own sign-in does: see
    /// [`AcpSession::signed_in`](super::host::AcpSession::signed_in).
    pub async fn signed_in(&self, method_id: &str) {
        self.server.signed_in(&self.peer, method_id).await;
    }

    /// Resolves when the connection closes.
    pub async fn closed(&self) {
        let mut shutdown = self.server.shutdown.clone();
        let _ = shutdown.wait_for(|done| *done).await;
    }
}
