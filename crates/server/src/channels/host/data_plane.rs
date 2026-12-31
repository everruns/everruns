//! A channel's session on a v2 data plane (data plane v2, step 11.5).
//!
//! The host creates the session as for any org (the control plane creates
//! it on the data plane, `data_plane::sessions`); what changes is where its
//! messages and events live. This module is the port's path for those.
//!
//! Decisions:
//! - A message is admitted on the data plane with its metadata (the
//!   platform's thread and channel ids) and its sender, under a fresh id.
//!   The shard answers whether it started a turn or steered the running one,
//!   which is what the host needs to know whether this message owes a reply.
//! - A picture or file a channel received is an upload; it is copied into
//!   the session's files on the data plane before the message is sent with
//!   its parts (`data_plane::attachments`, step 11.6), so the agent sees it
//!   as on v1.
//! - Events are the session's stream on the data plane, followed from the
//!   last sequence seen when the data plane cycles the connection, so the
//!   host sees one stream as it does on v1.
//! - History seeded into a new session goes through the data plane's own
//!   seed, which records it only while the session has no conversation yet.
//! - Reactions are not recorded on a v2 session yet (11.6); a reaction is
//!   logged and dropped rather than refused, so the channel keeps working.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::session_commands;
use std::time::Duration;

use everruns_contracts::runtime::channel::ChannelError;
use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::{MessageId, SessionId};
use everruns_core::RuntimeMessage;
use everruns_core::channel_runtime::{ChannelEventStream, DeliveryEvent, SendOutcome};
use futures::StreamExt;
use serde_json::{Value, json};

use crate::domains::data_plane::{DataPlane, for_org, org_public, sessions};
use crate::domains::messages::MessageService;

/// A dropped stream retries with bounded backoff until it delivers an event.
const RECONNECT_AFTER: Duration = Duration::from_millis(200);
const MAX_RECONNECT_AFTER: Duration = Duration::from_secs(5);

fn missing_session(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::NOT_FOUND)
}

/// One of the org's sessions that its data plane runs.
pub(super) struct DpSession {
    plane: std::sync::Arc<dyn DataPlane>,
    db: std::sync::Arc<crate::storage::StorageBackend>,
    org_id: i64,
    org: String,
    session: SessionId,
}

fn other(error: anyhow::Error) -> ChannelError {
    ChannelError::Other(error)
}

/// `session` when the org's data plane runs it; `None` for a session the
/// platform's workers run.
pub(super) async fn find(
    messages: &MessageService,
    org_id: i64,
    session: SessionId,
) -> Result<Option<DpSession>, ChannelError> {
    let cp = messages.data_plane();
    if !sessions::runs_on_data_plane(&cp, org_id, session)
        .await
        .map_err(other)?
    {
        return Ok(None);
    }
    let plane = for_org(&cp, org_id).await.map_err(other)?;
    Ok(Some(DpSession {
        plane: std::sync::Arc::from(plane),
        db: cp.db.clone(),
        org_id,
        org: org_public(org_id),
        session,
    }))
}

/// The body of the data plane's `messages` command for `message`.
pub(super) fn message_body(id: MessageId, message: &InputMessage) -> Value {
    let mut metadata = message.metadata.clone();
    // The host owns origin metadata, but a previous stamp is never a new
    // authority assertion. Normalize causal hints before binding this input.
    everruns_core::causal::sanitize_input_metadata(&mut metadata);
    if let Some(values) = metadata.as_mut() {
        values.remove(everruns_core::message::TRUSTED_PROVENANCE_METADATA_KEY);
        if values.is_empty() {
            metadata = None;
        }
    }
    json!({
        "id": id,
        "parts": message.content,
        "metadata": metadata,
        "external_actor": message.external_actor,
    })
}

/// What the host makes of the data plane's answer to an admission.
pub(super) fn outcome(id: MessageId, reply: &Value) -> SendOutcome {
    let input_message_id = id.to_string();
    match reply["disposition"].as_str() {
        Some("steered") => SendOutcome::Steered,
        Some("pending") => SendOutcome::Pending { input_message_id },
        _ => SendOutcome::Started { input_message_id },
    }
}

impl DpSession {
    pub(super) async fn send(
        &self,
        cp: &crate::domains::data_plane::ControlPlane,
        message: &InputMessage,
        stable_id: Option<uuid::Uuid>,
        provenance: &Value,
    ) -> Result<SendOutcome, ChannelError> {
        crate::domains::data_plane::attachments::stage(
            &self.db,
            self.plane.as_ref(),
            &self.org,
            self.org_id,
            self.session,
            &message.content,
        )
        .await
        .map_err(|error| other(error.context("the attachments were not copied to the session")))?;
        let id = stable_id.map(MessageId::from_uuid).unwrap_or_default();
        let mut body = message_body(id, message);
        if let Some(stamp) = crate::domains::messages::trusted_provenance::seal_for_plane(
            cp,
            self.plane.as_ref(),
            crate::domains::messages::trusted_provenance::Input {
                org: self.org_id,
                session: self.session,
                message: id,
                parts: &body["parts"],
                metadata: &body["metadata"],
                actor: &body["external_actor"],
            },
            provenance,
        )
        .await
        .map_err(other)?
        {
            if body["metadata"].is_null() {
                body["metadata"] = json!({});
            }
            body["metadata"][everruns_core::message::TRUSTED_PROVENANCE_METADATA_KEY] = stamp;
        }
        let reply = self
            .plane
            .session_command(&self.org, self.session, &session_commands::MESSAGES, &body)
            .await
            .map_err(|error| other(error.context("the data plane did not take the message")))?;
        Ok(outcome(id, &reply))
    }

    /// Cancel whichever turn runs now; a no-op when none does.
    pub(super) async fn cancel(&self) -> Result<(), ChannelError> {
        self.plane
            .session_command(
                &self.org,
                self.session,
                &session_commands::CANCEL_TURN,
                &json!({ "command": uuid::Uuid::new_v4() }),
            )
            .await
            .map_err(other)?;
        Ok(())
    }

    pub(super) async fn seed(&self, history: Vec<RuntimeMessage>) -> Result<(), ChannelError> {
        if history.is_empty() {
            return Ok(());
        }
        self.plane
            .session_command(
                &self.org,
                self.session,
                &session_commands::SEED,
                &json!({ "command": uuid::Uuid::new_v4(), "messages": history }),
            )
            .await
            .map_err(other)?;
        Ok(())
    }

    /// The session's events after `after`, then live, followed across the
    /// data plane cycling the connection.
    pub(super) async fn events(
        self,
        after: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError> {
        // The first connection's failure is the caller's; later ones retry.
        let first = self
            .plane
            .events(&self.org, self.session, after)
            .await
            .map_err(other)?;
        let state = (Some(first), self, after, RECONNECT_AFTER);
        let envelopes = futures::stream::unfold(
            state,
            |(mut current, me, mut last, mut delay)| async move {
                loop {
                    let stream = match current.as_mut() {
                        Some(stream) => stream,
                        None => {
                            tokio::time::sleep(delay).await;
                            match me.plane.events(&me.org, me.session, last).await {
                                Ok(stream) => current.insert(stream),
                                Err(error) => {
                                    if missing_session(&error) {
                                        tracing::debug!(session = %me.session, "channel: data plane session gone, stopping stream");
                                        return None;
                                    }
                                    tracing::debug!(session = %me.session, error = %error.with_causes(), "channel: data plane stream not reached, retrying");
                                    delay = delay.saturating_mul(2).min(MAX_RECONNECT_AFTER);
                                    continue;
                                }
                            }
                        }
                    };
                    match stream.next().await {
                        Some(envelope) => {
                            delay = RECONNECT_AFTER;
                            if let Some(sequence) = envelope["sequence"].as_i64() {
                                last = Some(last.map_or(sequence, |l| l.max(sequence)));
                            }
                            return Some((envelope, (current, me, last, delay)));
                        }
                        None => {
                            current = None;
                            delay = delay.saturating_mul(2).min(MAX_RECONNECT_AFTER);
                        }
                    }
                }
            },
        );
        Ok(envelopes
            .filter_map(|envelope| async move { DeliveryEvent::from_envelope(&envelope) })
            .boxed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime::message::ContentPart;

    #[test]
    fn a_message_goes_with_its_thread_sender_and_attachments() {
        let mut message =
            InputMessage::user("look at this").with_metadata("thread_ts", json!("1700000000.0001"));
        message.content.push(ContentPart::file(
            everruns_contracts::typed_id::FileId::new(),
        ));
        let body = message_body(MessageId::new(), &message);
        assert_eq!(body["metadata"]["thread_ts"], "1700000000.0001");
        assert_eq!(body["parts"][0]["text"], "look at this");
        assert_eq!(body["parts"][1]["type"], "file");
    }

    #[test]
    fn a_host_input_keeps_its_origin_but_replaces_stamps_and_sanitizes_causal_hints() {
        let origin = json!({"kind":"task_wake"});
        let message = InputMessage::user("scheduled work")
            .with_metadata(
                everruns_core::message::MESSAGE_ORIGIN_METADATA_KEY,
                origin.clone(),
            )
            .with_metadata(
                everruns_core::message::TRUSTED_PROVENANCE_METADATA_KEY,
                json!("old-stamp"),
            )
            .with_metadata(
                everruns_core::causal::TURN_TRACEPARENT_KEY,
                json!("untrusted"),
            )
            .with_metadata(
                everruns_core::causal::CAUSAL_LINKS_KEY,
                json!([{"baggage":"invalid"}]),
            )
            .with_metadata("source", json!("schedule"));
        let id = MessageId::new();
        let body = message_body(id, &message);
        assert_eq!(body["id"], json!(id));
        assert_eq!(
            body["metadata"][everruns_core::message::MESSAGE_ORIGIN_METADATA_KEY],
            origin
        );
        assert_eq!(body["metadata"]["source"], "schedule");
        for key in [
            everruns_core::message::TRUSTED_PROVENANCE_METADATA_KEY,
            everruns_core::causal::TURN_TRACEPARENT_KEY,
            everruns_core::causal::CAUSAL_LINKS_KEY,
        ] {
            assert!(body["metadata"].get(key).is_none(), "{body}");
        }
    }

    #[test]
    fn the_answer_says_whether_a_reply_is_owed() {
        let id = MessageId::new();
        assert!(matches!(
            outcome(id, &json!({ "disposition": "steered" })),
            SendOutcome::Steered
        ));
        assert!(matches!(
            outcome(id, &json!({ "disposition": "started" })),
            SendOutcome::Started { .. }
        ));
        assert!(matches!(
            outcome(id, &json!({ "disposition": "pending" })),
            SendOutcome::Pending { .. }
        ));
    }
}
