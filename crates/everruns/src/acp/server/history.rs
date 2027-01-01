//! Map only checkpoints that the host associates with visible user inputs.
//! A cursor is valid on the connection that announced it.
use super::*;
use everruns_core::{EventData, RuntimeMessageRole};

impl Live {
    pub(in crate::acp) fn announce_cursors(
        &self,
        peer: &Peer,
        replay: bool,
        events: &[everruns_core::Event],
    ) {
        let features = self.view.features;
        if !features.cursors || (!replay && !peer.shows_terminals()) {
            return;
        }
        let checkpoints = self.host.checkpoints();
        let mut announced = self.cursors.lock().unwrap();
        if replay {
            announced.clear();
        }
        for event in events {
            let EventData::InputMessage(input) = &event.data else {
                continue;
            };
            if input.message.role != RuntimeMessageRole::User
                || input.message.is_turn_continuation()
            {
                continue;
            }
            let Some(checkpoint) = event.sequence.and_then(|seq| checkpoints.get(&seq)) else {
                continue;
            };
            if announced.contains_key(checkpoint) {
                continue;
            }
            let id = input.message.id.to_string();
            #[cfg(feature = "acp-v2")]
            if let PeerLink::V2(link) = &peer.link {
                use agent_client_protocol::v2::schema as s;
                let mut caps = s::CursorCapabilities::new().fork(s::CursorForkCapabilities::new());
                if features.rewind {
                    caps = caps.rewind(s::CursorRewindCapabilities::new());
                }
                let anchor = s::CursorAnchor::UserMessage(s::CursorMessageAnchor::new(
                    id.clone(),
                    s::CursorAnchorPosition::Before,
                ));
                link.send(
                    &self.acp_id,
                    s::SessionUpdate::CursorUpdate(
                        s::CursorUpdate::new(checkpoint.clone())
                            .anchor(anchor)
                            .capabilities(caps),
                    ),
                );
                announced.insert(checkpoint.clone(), id);
                continue;
            }
            let caps = wire::CursorCapabilities::new().fork(wire::CursorForkCapabilities::new());
            let anchor = wire::CursorAnchor::UserMessage(wire::CursorMessageAnchor::new(
                id.clone(),
                wire::CursorAnchorPosition::Before,
            ));
            peer.session_update(
                &self.acp_id,
                SessionUpdate::CursorUpdate(
                    wire::CursorUpdate::new(checkpoint.clone())
                        .anchor(anchor)
                        .capabilities(caps),
                ),
            );
            announced.insert(checkpoint.clone(), id);
        }
    }

    fn cursor(&self, id: &str) -> Result<String> {
        self.cursors
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| invalid_params("unknown or stale cursor"))
    }

    #[cfg(feature = "acp-v2")]
    pub(in crate::acp) async fn rewind(&self, peer: &Peer, cursor: String) -> Result<()> {
        if !self.view.features.rewind {
            return Err(invalid_params("client did not negotiate rewind"));
        }
        self.cursor(&cursor)?;
        if let PeerLink::V2(link) = &peer.link {
            link.cancel_pending(&self.acp_id);
        }
        self.trigger_cancel();
        let _turn = self.turn_lock.lock().await;
        self.cursor(&cursor)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(invalid_params("closed session"));
        }
        self.host.rewind(&cursor).await?;
        let active = self.host.checkpoints();
        self.cursors
            .lock()
            .unwrap()
            .retain(|key, _| active.values().any(|id| id == key));
        if let PeerLink::V2(link) = &peer.link {
            use agent_client_protocol::v2::schema as s;
            link.send(
                &self.acp_id,
                s::SessionUpdate::SessionRewound(s::SessionRewound::new(cursor)),
            );
        }
        Ok(())
    }
}
pub(in crate::acp) async fn fork(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    source: String,
    cursor: Option<String>,
    cwd: PathBuf,
    mcp: ScopedMcpServers,
    mut extras: Extras,
) -> Result<Arc<Live>> {
    let parent = server
        .session(&source)
        .ok_or_else(|| invalid_params("load the source session before forking"))?;

    let features = *server.features.lock().unwrap();
    if !server.host.features().history {
        return Err(invalid_params("fork unavailable"));
    }
    let history = {
        let _turn = parent
            .turn_lock
            .try_lock()
            .map_err(|_| invalid_params("session is busy"))?;
        if parent.closed.load(Ordering::Acquire) {
            return Err(invalid_params("closed session"));
        }
        let before = cursor.as_deref().map(|id| parent.cursor(id)).transpose()?;
        parent.host.fork_history(before).await?
    };
    let view = Presentation::attach(features, &mut extras);
    let open = open_request(server, peer, cwd, None, mcp, extras);
    let host = server
        .host
        .open(open)
        .await
        .map_err(|_| internal_error("failed to open fork"))?;
    if let Err(error) = host.seed_history(history).await {
        // This new destination never reached the client. Release its session
        // lease before asking a persistent host to remove the partial copy.
        let id = host.session().session_id();
        host.close().await;
        drop(host);
        if server.host.features().delete_sessions
            && server.session(&id.to_string()).is_none()
            && let Err(cleanup) = server.host.delete_session(id).await
        {
            tracing::warn!(error = %cleanup.with_causes(), %id, "acp: failed to discard incomplete fork");
        }
        return Err(internal_error(error.to_string()));
    }
    Ok(register(server, peer, host, view).await)
}
