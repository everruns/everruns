//! Explicit provider API proof for the new bridge. This does not simulate a
//! native user message or claim Gateway-origin admission.
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use channelkit::{Adapter, ConversationKey, MessageRef, Provider};
use everruns_contracts::{
    runtime::channel::{
        ChannelDeliveryAdapter, ChannelError, DeliveryReceiptSink, DeliveryResult, DeliveryTarget,
        OutboundChannelMessage,
    },
    typed_id::SessionId,
};
use everruns_core::host::DirectEgressService;
use everruns_integrations::{
    channelkit_bridge::EgressTransport,
    discord_channel::{Discord, DiscordConfig},
};
use std::sync::{Arc, Mutex};

fn required(name: &str) -> Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .with_context(|| format!("{name} is required for designated live Discord tests"))
}
#[derive(Default)]
struct Receipts(Mutex<Vec<String>>);
#[async_trait]
impl DeliveryReceiptSink for Receipts {
    async fn confirmed(&self, reference: &str) -> Result<(), ChannelError> {
        self.0
            .lock()
            .map_err(|_| ChannelError::BadRequest("Receipt lock unavailable".into()))?
            .push(reference.into());
        Ok(())
    }
}

#[tokio::test]
async fn split_delivery_readback_and_cleanup() -> Result<()> {
    let config = DiscordConfig {
        application_id: required("DISCORD_APPLICATION_ID")?,
        guild_id: required("DISCORD_GUILD_ID")?,
        bot_user_id: required("DISCORD_BOT_USER_ID")?,
        channel_id: required("DISCORD_TEST_CHANNEL")?,
        public_key: required("DISCORD_PUBLIC_KEY")?,
        bot_token: required("DISCORD_BOT_TOKEN")?,
    };
    ensure!(config.validate(), "Invalid designated Discord fixture");
    let egress = Arc::new(DirectEgressService::for_runtime_traffic_from_env());
    let adapter = channelkit_discord::Discord::new(
        "everruns-discord-live",
        &config.application_id,
        &config.guild_id,
        &config.bot_user_id,
        &config.bot_token,
        &config.public_key,
    )?
    .transport(Arc::new(EgressTransport::new(egress.clone())));
    let key = ConversationKey::new(
        Provider::Discord,
        "everruns-discord-live",
        &config.channel_id,
        None,
    )?;
    let driver = Discord::new("everruns-discord-live", config);
    let receipts = Arc::new(Receipts::default());
    let mut context = DeliveryTarget::new(&key.channel, "").context("");
    context.egress = Some(egress);
    context.receipts = Some(receipts.clone());
    let nonce = format!("everruns-discord-{}", uuid::Uuid::new_v4());
    println!("Discord qualification nonce: {nonce}");
    let text = format!("{nonce}\n{}", "Ж".repeat(2100));
    let expected = text.clone();
    let result = async {
        let message = OutboundChannelMessage { session_id: SessionId::new(),
            text, thread_ref: String::new(), correlation_id: None };
        let mut outcome = DeliveryResult::Unknown { confirmed: vec![] };
        // Retry only explicit nonacceptance, as the host does. Never replay a
        // partial or ambiguous post to make a qualification test pass.
        for _ in 0..3 {
            outcome = driver.deliver(&message, &context).await;
            let delay = match &outcome {
                DeliveryResult::TransientError(_) => std::time::Duration::from_secs(1),
                DeliveryResult::RateLimited { retry_after } => (*retry_after).min(std::time::Duration::from_secs(10)),
                _ => break,
            };
            tokio::time::sleep(delay).await;
        }
        ensure!(matches!(outcome, DeliveryResult::Ok), "Discord bridge delivery did not confirm acceptance: {outcome:?}");
        let known = receipts.0.lock().map_err(|_| anyhow::anyhow!("Receipt lock unavailable"))?.clone();
        ensure!(known.len() == 2, "Expected two confirmed split messages");
        let page = adapter.history(&key, None, 20).await?;
        let mut readback = String::new();
        for id in &known {
            let message = page.messages.iter().find(|message| message.reference.id == *id)
                .context("Discord readback did not contain a confirmed part")?;
            readback.push_str(&message.text);
        }
        ensure!(readback == expected, "Discord split reply changed the original text");
        println!("Discord live bridge: two accepted split messages, provider readback and host receipts verified");
        Ok::<_, anyhow::Error>(())
    }.await;
    let known = receipts
        .0
        .lock()
        .map_err(|_| anyhow::anyhow!("Receipt lock unavailable"))?
        .clone();
    let mut cleanup_failed = false;
    for id in known {
        println!("Discord cleanup receipt: {id}");
        let target = MessageRef {
            conversation: key.clone(),
            id,
        };
        let mut cleaned = false;
        // DELETE is idempotent. A missing message proves cleanup, and a lost
        // acknowledgement can safely be retried for this exact test-owned ID.
        for _ in 0..3 {
            match adapter.delete(&target).await {
                Ok(()) => {
                    cleaned = true;
                    break;
                }
                Err(channelkit::Error::Rejected { code }) if code == "http_404" => {
                    cleaned = true;
                    break;
                }
                Err(channelkit::Error::RateLimited { retry_after }) => {
                    tokio::time::sleep(retry_after.min(std::time::Duration::from_secs(10))).await;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
            }
        }
        cleanup_failed |= !cleaned;
    }
    ensure!(
        !cleanup_failed,
        "Discord fixture cleanup failed; inspect the test-owned receipt IDs"
    );
    result
}
