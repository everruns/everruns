use crate::{
    domains::agent_channels::{
        ingress::{channel_liveness, row_to_ingress},
        record::ChannelType,
    },
    storage::{EncryptionService, StorageBackend},
};
use async_trait::async_trait;
use everruns_contracts::runtime::channel::{
    ChannelDeliveryAdapter, ChannelDriver, ChannelError, ChannelRequest, DeliveryContext,
    DeliveryResult, Inbound, OutboundChannelMessage,
};
use everruns_integrations::discord_channel::{Discord, DiscordConfig};
use std::sync::Arc;
use uuid::Uuid;

/// Long-running deliveries re-resolve credentials and publication before every
/// send. A driver captured when a turn started is not a credential authority.
pub(crate) struct DiscordHostDriver {
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    id: Uuid,
    inbound: Option<Inbound>,
}
impl DiscordHostDriver {
    pub(crate) fn new(
        db: Arc<StorageBackend>,
        encryption: Option<Arc<EncryptionService>>,
        id: Uuid,
    ) -> Self {
        Self {
            db,
            encryption,
            id,
            inbound: None,
        }
    }
    pub(crate) fn with_inbound(mut self, inbound: Inbound) -> Self {
        self.inbound = Some(inbound);
        self
    }
    // THREAT[TM-DISCORD-002]: channel liveness and current credentials are resolved server-side.
    async fn current(&self) -> Option<Discord> {
        let row = self.db.get_ingress_channel_by_id(self.id).await.ok()??;
        let (context, channel) = row_to_ingress(self.encryption.as_ref(), row).ok()?;
        if channel.channel_type != ChannelType::Discord
            || channel_liveness(&context, &channel).is_err()
        {
            return None;
        }
        let config: DiscordConfig = serde_json::from_value(channel.channel_config).ok()?;
        if !config.validate() || config.bot_token.is_empty() {
            return None;
        }
        Some(Discord::new(self.id.to_string(), config))
    }
}
#[async_trait]
impl ChannelDriver for DiscordHostDriver {
    async fn receive(&self, _: &ChannelRequest) -> Result<Inbound, ChannelError> {
        self.inbound.clone().ok_or_else(|| {
            ChannelError::Unauthorized("Discord requires an authenticated Gateway dispatch".into())
        })
    }
}
#[async_trait]
impl ChannelDeliveryAdapter for DiscordHostDriver {
    fn platform(&self) -> &str {
        "discord"
    }
    fn requires_checkpoint(&self) -> bool {
        true
    }
    async fn send_ack(&self, _: &str, _: &str, _: &DeliveryContext) -> DeliveryResult {
        DeliveryResult::Ok
    }
    async fn deliver(
        &self,
        message: &OutboundChannelMessage,
        context: &DeliveryContext,
    ) -> DeliveryResult {
        match self.current().await {
            Some(driver) => driver.deliver(message, context).await,
            // Retain pending output when a channel or its authority is unavailable.
            None => DeliveryResult::TransientError("Discord channel unavailable".into()),
        }
    }
}
