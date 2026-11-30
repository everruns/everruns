//! Discord Gateway messages on the shared channel host. Only an authenticated
//! Gateway owner may supply dispatches; ordinary HTTP requests are never trusted.
//! Channelkit owns parsing, provider scope, REST payloads and acceptance errors.
use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use channelkit::{Adapter, Content, EventKind};
use everruns_contracts::runtime::{
    channel::{
        ChannelDeliveryAdapter, ChannelDriver, ChannelError, ChannelRequest, DeliveryContext,
        DeliveryResult, DeliveryTarget, ExternalActor, Inbound, InboundChannelEvent,
        InboundMessage, OutboundChannelMessage,
    },
    egress::EgressService,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::channelkit_bridge::{EgressTransport, delivery_outcome};

/// Public IDs plus a write-only bot credential. Never Debug the token.
#[derive(Clone, Serialize, Deserialize)]
pub struct DiscordConfig {
    pub application_id: String,
    pub guild_id: String,
    pub bot_user_id: String,
    pub channel_id: String,
    pub public_key: String,
    #[serde(default)]
    pub bot_token: String,
}

impl DiscordConfig {
    pub fn validate(&self) -> bool {
        [
            &self.application_id,
            &self.guild_id,
            &self.bot_user_id,
            &self.channel_id,
        ]
        .into_iter()
        .all(|id| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && id.parse::<u64>().is_ok_and(|n| n > 0)
        }) && self.public_key.len() == 64
            && self.public_key.bytes().all(|b| b.is_ascii_hexdigit())
            && self.bot_token.len() <= 4096
            && !self.bot_token.contains(['\r', '\n'])
    }
}

#[derive(Clone)]
pub struct Discord {
    installation: String,
    config: DiscordConfig,
    /// Verified in-process input, never derived from an HTTP path or header.
    inbound: Option<InboundMessage>,
}

impl Discord {
    pub fn new(installation: impl Into<String>, config: DiscordConfig) -> Self {
        Self {
            installation: installation.into(),
            config,
            inbound: None,
        }
    }

    fn adapter(
        &self,
        egress: Option<Arc<dyn EgressService>>,
    ) -> channelkit::Result<channelkit_discord::Discord> {
        let adapter = channelkit_discord::Discord::new(
            &self.installation,
            &self.config.application_id,
            &self.config.guild_id,
            &self.config.bot_user_id,
            &self.config.bot_token,
            &self.config.public_key,
        )?;
        Ok(match egress {
            Some(egress) => adapter.transport(Arc::new(EgressTransport::new(egress))),
            None => adapter,
        })
    }

    /// Normalize only dispatches from the host's authenticated Gateway session.
    /// Edits/deletions never become new turns. A mention or a reply to this bot
    /// is required, and the configured native channel (including a thread) is
    /// the conversation boundary. No secret enters a delivery target or event.
    pub fn gateway_dispatch(
        &self,
        session: &str,
        sequence: u64,
        event: &str,
        data: &Value,
    ) -> Result<Option<Self>, ChannelError> {
        if event != "MESSAGE_CREATE"
            || data["guild_id"] != self.config.guild_id
            || data["channel_id"] != self.config.channel_id
        {
            return Ok(None);
        }
        let events = self
            .adapter(None)
            .and_then(|adapter| adapter.receive_gateway_dispatch(session, sequence, event, data))
            .map_err(|_| ChannelError::BadRequest("Invalid Discord Gateway message".into()))?;
        let Some(message) = events.into_iter().find_map(|event| match event.kind {
            EventKind::Message(message) => Some(message),
            _ => None,
        }) else {
            return Ok(None);
        };
        if !message.mentioned
            && data["referenced_message"]["author"]["id"] != self.config.bot_user_id
        {
            return Ok(None);
        }
        let text = message
            .text
            .replace(&format!("<@{}>", self.config.bot_user_id), "")
            .replace(&format!("<@!{}>", self.config.bot_user_id), "")
            .trim()
            .to_string();
        if text.is_empty() || text.len() > 64 * 1024 {
            return Ok(None);
        }
        let id = message.reference.id;
        let mut driver = self.clone();
        driver.inbound = Some(InboundMessage {
            event: InboundChannelEvent {
                actor: ExternalActor {
                    actor_id: message.author.id,
                    actor_name: message.author.display_name,
                    source: "discord".into(),
                    metadata: None,
                },
                text,
                attachments: vec![],
                // Stable across a fresh identify, not merely Gateway resume.
                dedup_key: format!("discord:message:{id}"),
                thread_ref: Some(self.config.channel_id.clone()),
                routing_metadata: HashMap::new(),
                message_metadata: serde_json::Map::from_iter([
                    ("discord_message_id".into(), json!(id)),
                    ("discord_channel_id".into(), json!(self.config.channel_id)),
                    ("discord_guild_id".into(), json!(self.config.guild_id)),
                ]),
            },
            reply_to: DeliveryTarget::new(&self.config.channel_id, id),
        });
        Ok(Some(driver))
    }
}

#[async_trait]
impl ChannelDriver for Discord {
    async fn receive(&self, _: &ChannelRequest) -> Result<Inbound, ChannelError> {
        self.inbound
            .clone()
            .map(|message| Inbound::Message(Box::new(message)))
            .ok_or_else(|| {
                ChannelError::Unauthorized(
                    "Discord requires an authenticated Gateway dispatch".into(),
                )
            })
    }
}

#[async_trait]
impl ChannelDeliveryAdapter for Discord {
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
        if message.text.len() > channelkit::MAX_OUTPUT_BYTES {
            return DeliveryResult::PermanentError("Discord reply exceeds the output limit".into());
        }
        if context.channel_id != self.config.channel_id || context.egress.is_none() {
            return DeliveryResult::PermanentError(
                "Discord destination or host egress unavailable".into(),
            );
        }
        let adapter = match self.adapter(context.egress.clone()) {
            Ok(adapter) => adapter,
            Err(_) => {
                return DeliveryResult::PermanentError("Discord configuration unavailable".into());
            }
        };
        let key = match channelkit::ConversationKey::new(
            channelkit::Provider::Discord,
            &self.installation,
            &context.channel_id,
            None,
        ) {
            Ok(key) => key,
            Err(_) => return DeliveryResult::PermanentError("Invalid Discord destination".into()),
        };
        let chars: Vec<char> = message.text.chars().collect();
        let mut confirmed = Vec::new();
        for part in chars.chunks(2000) {
            let result = adapter
                .post(&key, Content::Markdown(part.iter().collect()))
                .await;
            let receipt = match result {
                Ok(receipt) => receipt,
                Err(error) => {
                    let cause = delivery_outcome(
                        &error,
                        |code| {
                            matches!(
                                code,
                                "http_400"
                                    | "http_401"
                                    | "http_403"
                                    | "http_404"
                                    | "http_405"
                                    | "http_413"
                            )
                        },
                        |reference| reference.id.clone(),
                    );
                    return if confirmed.is_empty() {
                        cause
                    } else {
                        DeliveryResult::Partial {
                            confirmed,
                            cause: Box::new(cause),
                        }
                    };
                }
            };
            for reference in receipt.messages {
                tracing::info!(installation = %self.installation, message_id = %reference.id, "Discord message accepted");
                if let Some(sink) = &context.receipts
                    && sink.confirmed(&reference.id).await.is_err()
                {
                    confirmed.push(reference.id);
                    return DeliveryResult::Unknown { confirmed };
                }
                confirmed.push(reference.id);
            }
        }
        DeliveryResult::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime::egress::*;
    use std::{collections::BTreeMap, sync::Mutex};

    struct FakeEgress {
        posts: Mutex<Vec<Value>>,
        fail_second: bool,
        reject_post: bool,
    }
    #[async_trait]
    impl EgressService for FakeEgress {
        async fn send(&self, _: EgressRequest) -> EgressResult<EgressResponse> {
            unreachable!()
        }
        async fn send_stream(&self, request: EgressRequest) -> EgressResult<EgressStreamResponse> {
            assert!(request.dns_pinning_required);
            assert!(
                request
                    .url
                    .starts_with("https://discord.com/api/v10/channels/40")
            );
            let value = if request.method == "POST" {
                let mut posts = self.posts.lock().unwrap();
                posts.push(serde_json::from_slice(&request.body).unwrap());
                if self.fail_second && posts.len() == 2 {
                    return Err(EgressError::Transport(
                        "private credential-bearing diagnostic".into(),
                    ));
                }
                json!({"id":(60 + posts.len()).to_string()})
            } else {
                json!({"guild_id":"20"})
            };
            Ok(EgressStreamResponse {
                status: if self.reject_post && request.method == "POST" {
                    403
                } else {
                    200
                },
                headers: BTreeMap::new(),
                body: Box::pin(futures::stream::iter([Ok(
                    serde_json::to_vec(&value).unwrap()
                )])),
            })
        }
    }
    #[derive(Default)]
    struct Receipts(Mutex<Vec<String>>);
    #[async_trait]
    impl everruns_contracts::runtime::channel::DeliveryReceiptSink for Receipts {
        async fn confirmed(&self, reference: &str) -> Result<(), ChannelError> {
            self.0.lock().unwrap().push(reference.into());
            Ok(())
        }
    }
    #[tokio::test]
    async fn split_posts_commit_receipts_and_unknown_acceptance_never_retries() {
        for fail_second in [false, true] {
            let egress = Arc::new(FakeEgress {
                posts: Mutex::new(vec![]),
                fail_second,
                reject_post: false,
            });
            let receipts = Arc::new(Receipts::default());
            let mut context = DeliveryTarget::new("40", "50").context("");
            context.egress = Some(egress.clone());
            context.receipts = Some(receipts.clone());
            let outcome = driver()
                .deliver(
                    &OutboundChannelMessage {
                        session_id: everruns_contracts::typed_id::SessionId::new(),
                        text: "Ж".repeat(2100),
                        thread_ref: "50".into(),
                        correlation_id: None,
                    },
                    &context,
                )
                .await;
            let posts = egress.posts.lock().unwrap();
            assert_eq!(posts.len(), 2);
            assert_eq!(posts[0]["content"].as_str().unwrap().chars().count(), 2000);
            assert_eq!(posts[0]["allowed_mentions"]["parse"], json!([]));
            if fail_second {
                assert_eq!(receipts.0.lock().unwrap().as_slice(), &["61"]);
                assert!(
                    matches!(outcome, DeliveryResult::Partial { confirmed, cause }
                    if confirmed == vec!["61"] && matches!(*cause, DeliveryResult::Unknown { .. }))
                );
            } else {
                assert!(matches!(outcome, DeliveryResult::Ok));
            }
        }
    }
    #[tokio::test]
    async fn provider_http_permission_rejection_is_permanent() {
        let egress = Arc::new(FakeEgress {
            posts: Mutex::new(vec![]),
            fail_second: false,
            reject_post: true,
        });
        let mut context = DeliveryTarget::new("40", "50").context("");
        context.egress = Some(egress.clone());
        let outcome = driver()
            .deliver(
                &OutboundChannelMessage {
                    session_id: everruns_contracts::typed_id::SessionId::new(),
                    text: "denied".into(),
                    thread_ref: "50".into(),
                    correlation_id: None,
                },
                &context,
            )
            .await;
        assert!(matches!(outcome, DeliveryResult::PermanentError(_)));
        assert_eq!(egress.posts.lock().unwrap().len(), 1);
    }
    fn driver() -> Discord {
        Discord::new(
            "installation-one",
            DiscordConfig {
                application_id: "10".into(),
                guild_id: "20".into(),
                bot_user_id: "30".into(),
                channel_id: "40".into(),
                public_key: "00".repeat(32),
                bot_token: "fixture-secret".into(),
            },
        )
    }
    fn message() -> Value {
        json!({"id":"50","guild_id":"20","channel_id":"40", "author":{"id":"60","username":"Person"},
            "content":"<@30> Hello", "mentions":[{"id":"30"}]})
    }
    #[tokio::test]
    async fn only_verified_gateway_inputs_and_stable_scoped_mentions_start_turns() {
        let driver = driver();
        assert!(
            driver
                .receive(&ChannelRequest::json(&message()))
                .await
                .is_err()
        );
        let first = driver
            .gateway_dispatch("session-one", 1, "MESSAGE_CREATE", &message())
            .unwrap()
            .unwrap();
        let second = driver
            .gateway_dispatch("session-two", 2, "MESSAGE_CREATE", &message())
            .unwrap()
            .unwrap();
        let a = first.inbound.unwrap();
        let b = second.inbound.unwrap();
        assert_eq!(a.event.dedup_key, b.event.dedup_key);
        assert_eq!(a.event.text, "Hello");
        assert_eq!(a.event.actor.source, "discord");
        assert!(!format!("{:?}", a.reply_to).contains("fixture-secret"));
        for (field, value) in [
            ("guild_id", json!("21")),
            ("channel_id", json!("41")),
            ("mentions", json!([])),
        ] {
            let mut body = message();
            body[field] = value;
            assert!(
                driver
                    .gateway_dispatch("session", 1, "MESSAGE_CREATE", &body)
                    .unwrap()
                    .is_none()
            );
        }
        let mut bot = message();
        bot["author"]["bot"] = json!(true);
        assert!(
            driver
                .gateway_dispatch("session", 1, "MESSAGE_CREATE", &bot)
                .unwrap()
                .is_none()
        );
        assert!(
            driver
                .gateway_dispatch("session", 1, "MESSAGE_UPDATE", &message())
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn configuration_rejects_path_headers_and_invalid_ids() {
        let mut config = driver().config;
        assert!(config.validate());
        config.guild_id = "../20".into();
        assert!(!config.validate());
        config.guild_id = "20".into();
        config.bot_token = "bad\r\nheader".into();
        assert!(!config.validate());
    }
}
