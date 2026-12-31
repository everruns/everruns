//! The channel host's store on PostgreSQL (migration 210; message links in
//! `channel_message_links`; coordinated conversations in
//! `channel_conversations`).
//!
//! Decision: the host names a server channel by its row's internal id (see
//! [`super::resolver`]), so every key here is that id. A name that is not one
//! cannot have rows: lookups find nothing and writes are refused.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::runtime::channel::{ChannelError, DeliveryTarget};
use everruns_contracts::runtime::channel_conversation::ConversationRecord;
use everruns_core::channel_runtime::{
    ChannelStore, DeliveryCheckpoint, LinkedMessage, PendingDelivery, PendingDeliveryHandoff,
};
use uuid::Uuid;

use crate::storage::{ChannelPendingDeliveryRow, StorageBackend};

/// [`ChannelStore`] over the server's database.
#[derive(Clone)]
pub struct PgChannelStore {
    db: Arc<StorageBackend>,
}

impl PgChannelStore {
    /// Credential-free producer identity; a prepared task cannot become an
    /// ordinary channel input if its durable receipt has disappeared.
    pub(crate) const SCHEDULED_TASK_TARGET_KEY: &'static str = "_scheduled_channel_task";

    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self { db }
    }
}

fn channel_id(channel: &str) -> Result<Uuid, ChannelError> {
    Uuid::parse_str(channel)
        .map_err(|_| ChannelError::NotFound(format!("channel {channel} is not a server channel")))
}

fn session_uuid(session_id: &str) -> Result<Uuid, ChannelError> {
    session_id
        .parse::<everruns_contracts::typed_id::SessionId>()
        .map(|id| id.uuid())
        .map_err(|_| ChannelError::BadRequest(format!("bad session id {session_id}")))
}

fn session_string(session_id: Uuid) -> String {
    everruns_contracts::typed_id::SessionId::from_uuid(session_id).to_string()
}

#[async_trait]
impl ChannelStore for PgChannelStore {
    fn supports_delivery_checkpoints(&self) -> bool {
        true
    }

    async fn delivery_checkpoint(
        &self,
        session_id: &str,
        input_message_id: &str,
    ) -> Result<Option<DeliveryCheckpoint>, ChannelError> {
        self.db
            .channel_delivery_checkpoint(session_uuid(session_id)?, input_message_id)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ChannelError::Session("invalid delivery checkpoint".into()))
    }

    async fn save_delivery_checkpoint(
        &self,
        session_id: &str,
        input_message_id: &str,
        holder: &str,
        checkpoint: &DeliveryCheckpoint,
    ) -> Result<(), ChannelError> {
        let state = serde_json::to_value(checkpoint).map_err(anyhow::Error::from)?;
        Ok(self
            .db
            .save_channel_delivery_checkpoint(
                session_uuid(session_id)?,
                input_message_id,
                holder,
                &state,
            )
            .await?)
    }

    async fn complete_delivery(
        &self,
        session_id: &str,
        input_message_id: &str,
        holder: &str,
    ) -> Result<(), ChannelError> {
        Ok(self
            .db
            .complete_channel_delivery(session_uuid(session_id)?, input_message_id, holder)
            .await?)
    }

    fn spawn_delivery(&self, task: futures::future::BoxFuture<'static, ()>) {
        crate::storage::transaction::spawn_after_commit(task);
    }

    async fn session_for(&self, channel: &str, key: &str) -> Result<Option<String>, ChannelError> {
        let Ok(channel_id) = channel_id(channel) else {
            return Ok(None);
        };
        Ok(self
            .db
            .channel_binding(channel_id, key)
            .await?
            .map(session_string))
    }

    async fn bind(
        &self,
        channel: &str,
        key: &str,
        session_id: &str,
    ) -> Result<String, ChannelError> {
        let bound = self
            .db
            .bind_channel_session(channel_id(channel)?, key, session_uuid(session_id)?)
            .await?;
        Ok(session_string(bound))
    }

    async fn first_sighting(&self, channel: &str, dedup_key: &str) -> Result<bool, ChannelError> {
        Ok(self
            .db
            .record_channel_delivery_key(channel_id(channel)?, dedup_key)
            .await?)
    }

    async fn save_pending(
        &self,
        pending: &PendingDelivery,
        holder: &str,
        lease: Duration,
    ) -> Result<(), ChannelError> {
        let row = ChannelPendingDeliveryRow {
            channel_id: channel_id(&pending.channel)?,
            session_id: session_uuid(&pending.session_id)?,
            input_message_id: pending.input_message_id.clone(),
            target: serde_json::to_value(&pending.target).map_err(anyhow::Error::from)?,
            after_sequence: pending.after_sequence,
        };
        Ok(self
            .db
            .save_channel_pending_delivery(&row, holder, lease)
            .await?)
    }

    async fn handoff_pending(
        &self,
        pending: &PendingDelivery,
        holder: &str,
        lease: Duration,
    ) -> Result<PendingDeliveryHandoff, ChannelError> {
        let channel = channel_id(&pending.channel)?;
        let session = session_uuid(&pending.session_id)?;
        crate::storage::transaction::scope(
            &self.db,
            async {
                // THREAT[TM-TENANT]: the producer receipt must name this exact
                // session and the channel's tenant. A stale lease may still
                // finish admission, but cannot recreate already handed-off output.
                let fire: Option<(String, i64, bool)> = sqlx::query_as(
                    "SELECT session_id, org_id, sent_at IS NOT NULL
                       FROM dp_schedule_fires WHERE message_id = $1 FOR UPDATE",
                )
                .bind(&pending.input_message_id)
                .fetch_optional(self.db.database().tx_pool())
                .await
                .map_err(anyhow::Error::from)?;
                if let Some((ref fire_session, fire_org, sent)) = fire {
                    let same_tenant: bool = sqlx::query_scalar(
                        "SELECT EXISTS (
                            SELECT 1 FROM agent_channels c
                            JOIN agents a ON a.id = c.agent_id
                            JOIN sessions s ON s.org_id = a.org_id
                            JOIN channel_bindings b ON b.channel_id = c.id AND b.session_id = s.id
                            WHERE c.id = $1 AND s.id = $2 AND a.org_id = $3)",
                    )
                    .bind(channel)
                    .bind(session)
                    .bind(fire_org)
                    .fetch_one(self.db.database().tx_pool())
                    .await
                    .map_err(anyhow::Error::from)?;
                    if fire_session != &pending.session_id || !same_tenant {
                        return Err(ChannelError::Unauthorized(
                            "schedule delivery does not belong to this channel session".into(),
                        ));
                    }
                    if sent {
                        return Ok(PendingDeliveryHandoff::AlreadyHandedOff);
                    }
                }
                let message = pending
                    .input_message_id
                    .parse::<everruns_contracts::typed_id::MessageId>()
                    .ok();
                let scheduled = if let Some(message) = message {
                    self.db
                        .lock_scheduled_channel_handoff(
                            message,
                            everruns_contracts::typed_id::SessionId::from_uuid(session),
                            channel,
                        )
                        .await?
                } else {
                    None
                };
                if let Some(task) = pending.target.extra.get(Self::SCHEDULED_TASK_TARGET_KEY)
                    && (message.is_none_or(|message| message.uuid().to_string() != *task)
                        || scheduled.is_none())
                {
                    return Err(ChannelError::Other(anyhow::anyhow!(
                        "prepared channel producer receipt is missing or mismatched"
                    )));
                }
                if fire.is_some() && scheduled.is_some() {
                    return Err(ChannelError::Other(anyhow::anyhow!(
                        "ambiguous channel producer receipts"
                    )));
                }
                if scheduled == Some(true) {
                    return Ok(PendingDeliveryHandoff::AlreadyHandedOff);
                }
                self.save_pending(pending, holder, lease).await?;
                if scheduled == Some(false)
                    && let Some(message) = message
                {
                    self.db
                        .finish_scheduled_channel_handoff(
                            message,
                            everruns_contracts::typed_id::SessionId::from_uuid(session),
                        )
                        .await?;
                }
                if fire.is_some() {
                    sqlx::query(
                        "UPDATE dp_schedule_fires
                        SET sent_at = NOW(), sent_via = 'channel' WHERE message_id = $1",
                    )
                    .bind(&pending.input_message_id)
                    .execute(self.db.database().tx_pool())
                    .await
                    .map_err(anyhow::Error::from)?;
                }
                Ok(PendingDeliveryHandoff::Saved)
            },
            ChannelError::Other,
        )
        .await
    }

    async fn renew_pending(
        &self,
        session_id: &str,
        input_message_id: &str,
        holder: &str,
        lease: Duration,
    ) -> Result<(), ChannelError> {
        Ok(self
            .db
            .renew_channel_pending_delivery(
                session_uuid(session_id)?,
                input_message_id,
                holder,
                lease,
            )
            .await?)
    }

    async fn clear_pending(
        &self,
        session_id: &str,
        input_message_id: &str,
    ) -> Result<(), ChannelError> {
        Ok(self
            .db
            .clear_channel_pending_delivery(session_uuid(session_id)?, input_message_id)
            .await?)
    }

    async fn claim_pending(
        &self,
        holder: &str,
        lease: Duration,
    ) -> Result<Vec<PendingDelivery>, ChannelError> {
        let rows = self
            .db
            .claim_channel_pending_deliveries(holder, lease)
            .await?;
        let mut pending = Vec::with_capacity(rows.len());
        for row in rows {
            match serde_json::from_value::<DeliveryTarget>(row.target) {
                Ok(target) => pending.push(PendingDelivery {
                    channel: row.channel_id.to_string(),
                    session_id: session_string(row.session_id),
                    input_message_id: row.input_message_id,
                    target,
                    after_sequence: row.after_sequence,
                }),
                // Unreadable now means unreadable on every later claim too.
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), session_id = %row.session_id, "channel host: unreadable delivery target; output ledgers are retained");
                    if self
                        .db
                        .channel_delivery_checkpoint(row.session_id, &row.input_message_id)
                        .await?
                        .is_some()
                    {
                        self.db
                            .release_channel_pending_delivery(
                                row.session_id,
                                &row.input_message_id,
                                holder,
                            )
                            .await?;
                    } else {
                        self.db
                            .clear_channel_pending_delivery(row.session_id, &row.input_message_id)
                            .await?;
                    }
                }
            }
        }
        Ok(pending)
    }

    async fn release_pending(
        &self,
        session_id: &str,
        input_message_id: &str,
        holder: &str,
    ) -> Result<(), ChannelError> {
        Ok(self
            .db
            .release_channel_pending_delivery(session_uuid(session_id)?, input_message_id, holder)
            .await?)
    }

    async fn link_message(
        &self,
        channel: &str,
        message_key: &str,
        message: &LinkedMessage,
    ) -> Result<(), ChannelError> {
        Ok(self
            .db
            .link_channel_message(
                channel_id(channel)?,
                message_key,
                session_uuid(&message.session_id)?,
                &message.message_id,
            )
            .await?)
    }

    async fn record_input_target(
        &self,
        channel: &str,
        message: &LinkedMessage,
        message_key: Option<&str>,
        target: &DeliveryTarget,
    ) -> Result<(), ChannelError> {
        let target_json = serde_json::to_value(target)
            .map_err(|e| ChannelError::Other(anyhow::anyhow!("reply target: {e}")))?;
        Ok(self
            .db
            .record_channel_input_target(
                session_uuid(&message.session_id)?,
                &message.message_id,
                channel_id(channel)?,
                message_key,
                &target.thread_ref,
                &target_json,
            )
            .await?)
    }

    async fn linked_message(
        &self,
        channel: &str,
        message_key: &str,
    ) -> Result<Option<LinkedMessage>, ChannelError> {
        let Ok(channel_id) = channel_id(channel) else {
            return Ok(None);
        };
        Ok(self
            .db
            .channel_linked_message(channel_id, message_key)
            .await?
            .map(|(session_id, message_id)| LinkedMessage {
                session_id: session_string(session_id),
                message_id,
            }))
    }

    async fn message_key(
        &self,
        channel: &str,
        message: &LinkedMessage,
    ) -> Result<Option<String>, ChannelError> {
        let Ok(channel_id) = channel_id(channel) else {
            return Ok(None);
        };
        Ok(self
            .db
            .channel_message_key(
                channel_id,
                session_uuid(&message.session_id)?,
                &message.message_id,
            )
            .await?)
    }

    async fn conversation(
        &self,
        channel: &str,
        key: &str,
    ) -> Result<Option<ConversationRecord>, ChannelError> {
        let Ok(channel_id) = channel_id(channel) else {
            return Ok(None);
        };
        self.db
            .channel_conversation(channel_id, key)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ChannelError::Session("invalid conversation record".into()))
    }

    async fn save_conversation(
        &self,
        channel: &str,
        record: &ConversationRecord,
    ) -> Result<(), ChannelError> {
        save_conversation(&self.db, channel_id(channel)?, record).await
    }
}

/// Save a coordinated channel's conversation record, with its linked work
/// indexed for lookups by thread.
pub(crate) async fn save_conversation(
    db: &StorageBackend,
    channel_id: Uuid,
    record: &ConversationRecord,
) -> Result<(), ChannelError> {
    let value = serde_json::to_value(record).map_err(anyhow::Error::from)?;
    let work: Vec<String> = record
        .work
        .iter()
        .map(|work| work.session_id.clone())
        .collect();
    Ok(db
        .save_channel_conversation(channel_id, &record.key, &value, &work)
        .await?)
}
