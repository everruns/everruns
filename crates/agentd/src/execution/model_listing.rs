//! Listing the models a provider offers, on an executor.
//!
//! Decisions:
//! - The vendor is asked by an executor, never the gateway: only executors
//!   open secrets, and `env` and `resolve` values exist only there.
//! - Executors take no incoming API calls, so the directory shard's leader
//!   holds a small queue: a gateway asks it and waits, an executor
//!   long-polls it, asks the vendor and posts the answer. The queue is in
//!   memory; a leader change fails the listing and the caller asks again.
//!   `agentd serve` takes the same path, so there is one to test.
//! - The answer never carries credentials: a vendor's error is cut to a
//!   line and the values the call was made with are blanked in it.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Json, Router};
use everruns::hosting::services::{DriverRegistry, ProviderConfig};
use everruns_contracts::DiscoveredProviderModel;
use everruns_contracts::model_discovery::{
    list_openai_compatible_models_best_effort, normalize_and_enrich,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::executor::Executor;
use crate::node::Node;

type ApiError = (axum::http::StatusCode, String);

/// How long the leader holds an executor's empty poll.
const POLL: Duration = Duration::from_secs(20);
/// How long an executor may take to open the key and ask the vendor.
const VENDOR: Duration = Duration::from_secs(20);
/// How long a gateway's request waits for an executor's answer.
const WAIT: Duration = Duration::from_secs(30);
/// How long a gateway waits for the leader, answer included.
pub(crate) const REQUEST: Duration = Duration::from_secs(35);
/// An executor's pause after a poll that failed: no leader yet, or a node
/// too old to know the route.
const RETRY: Duration = Duration::from_secs(5);
/// Listings one executor runs at once.
const AT_ONCE: usize = 4;
/// Listings the leader holds at once.
const QUEUED: usize = 256;
const MAX_MODELS: usize = 5_000;
const MAX_TEXT: usize = 500;
const MAX_ANSWER_BYTES: usize = 16 << 20;

/// One model of a listing; what the vendor or the model registry does not
/// say is left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListedModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
}

impl From<DiscoveredProviderModel> for ListedModel {
    fn from(model: DiscoveredProviderModel) -> Self {
        let profile = model.profile.as_ref();
        let limits = profile.and_then(|p| p.limits.as_ref());
        Self {
            context_window: limits.map(|l| l.context).filter(|n| *n > 0),
            max_output_tokens: limits.map(|l| l.output).filter(|n| *n > 0),
            tool_call: profile.map(|p| p.tool_call),
            reasoning: profile.map(|p| p.reasoning),
            id: model.model_id,
            name: model.display_name,
            description: model.description.map(|text| shorten(&text)),
        }
    }
}

/// What came of asking for a provider's models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Listing {
    Listed {
        models: Vec<ListedModel>,
    },
    /// The driver has no listing, or none for this endpoint.
    Unsupported,
    /// The key could not be opened, or the vendor refused or failed.
    Failed {
        reason: String,
    },
    /// No executor answered in time.
    Unanswered,
}

/// Whose models to list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ask {
    pub org: String,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Ticket {
    id: uuid::Uuid,
    #[serde(flatten)]
    ask: Ask,
}

#[derive(Debug, Serialize, Deserialize)]
struct Answer {
    id: uuid::Uuid,
    listing: Listing,
}

/// The leader's open listings.
#[derive(Default)]
pub struct Listings {
    open: Mutex<Open>,
    arrived: tokio::sync::Notify,
}

#[derive(Default)]
struct Open {
    waiting: VecDeque<Ticket>,
    answers: HashMap<uuid::Uuid, oneshot::Sender<Listing>>,
}

/// Forgets a listing when its caller stops waiting.
struct Asked<'a> {
    listings: &'a Listings,
    id: uuid::Uuid,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let mut open = self.listings.open.lock();
        open.answers.remove(&self.id);
        open.waiting.retain(|ticket| ticket.id != self.id);
    }
}

impl Listings {
    async fn ask(&self, ask: Ask, wait: Duration) -> Listing {
        let id = uuid::Uuid::new_v4();
        let (answer, answered) = oneshot::channel();
        {
            let mut open = self.open.lock();
            if open.answers.len() >= QUEUED {
                return Listing::Unanswered;
            }
            open.answers.insert(id, answer);
            open.waiting.push_back(Ticket { id, ask });
        }
        let _asked = Asked { listings: self, id };
        self.arrived.notify_one();
        match tokio::time::timeout(wait, answered).await {
            Ok(Ok(listing)) => listing,
            _ => Listing::Unanswered,
        }
    }

    async fn take(&self, wait: Duration) -> Option<Ticket> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            {
                let mut open = self.open.lock();
                if let Some(ticket) = open.waiting.pop_front() {
                    // One wakeup may stand for several arrivals.
                    if !open.waiting.is_empty() {
                        self.arrived.notify_one();
                    }
                    return Some(ticket);
                }
            }
            tokio::time::timeout_at(deadline, self.arrived.notified())
                .await
                .ok()?;
        }
    }

    fn answer(&self, answer: Answer) {
        if let Some(waiting) = self.open.lock().answers.remove(&answer.id) {
            let _ = waiting.send(answer.listing);
        }
    }
}

/// The queue's routes on a node, for gateways and executors.
pub(crate) fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/models/list", post(shard_list))
        .route("/shard/models/pull", post(shard_pull))
        .route(
            "/shard/models/answer",
            post(shard_answer).layer(DefaultBodyLimit::max(MAX_ANSWER_BYTES)),
        )
        .with_state(node)
}

async fn shard_list(
    State(node): State<Arc<Node>>,
    Json(ask): Json<Ask>,
) -> Result<Json<Listing>, ApiError> {
    crate::gateway_dp::leader_only(&node)?;
    Ok(Json(node.listings.ask(ask, WAIT).await))
}

async fn shard_pull(State(node): State<Arc<Node>>) -> Result<Json<Option<Ticket>>, ApiError> {
    crate::gateway_dp::leader_only(&node)?;
    Ok(Json(node.listings.take(POLL).await))
}

async fn shard_answer(
    State(node): State<Arc<Node>>,
    Json(answer): Json<Answer>,
) -> Result<Json<()>, ApiError> {
    crate::gateway_dp::leader_only(&node)?;
    node.listings.answer(answer);
    Ok(Json(()))
}

impl Executor {
    /// Take listings from the directory shard and answer them.
    pub(crate) async fn listings_loop(self: Arc<Self>) {
        let running = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        while !self.draining() {
            let Ok(permit) = running.clone().acquire_owned().await else {
                return;
            };
            let ticket = match self.cfg.topology.read() {
                Ok(topology) => {
                    self.remote
                        .post_each::<_, Option<Ticket>>(
                            topology.directory_shard,
                            "/shard/models/pull",
                            &serde_json::json!({}),
                            POLL + Duration::from_secs(5),
                        )
                        .await
                }
                Err(error) => Err(error),
            };
            match ticket {
                Ok(Some(ticket)) => {
                    let executor = self.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        executor.answer(ticket).await;
                    });
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(error = %error.with_causes(), "model listings not polled");
                    tokio::time::sleep(RETRY).await;
                }
            }
        }
    }

    async fn answer(&self, ticket: Ticket) {
        let listing = tokio::time::timeout(VENDOR, self.list_models(&ticket.ask))
            .await
            .unwrap_or_else(|_| Listing::Failed {
                reason: "the provider did not answer in time".into(),
            });
        let answer = Answer {
            id: ticket.id,
            listing,
        };
        let Ok(topology) = self.cfg.topology.read() else {
            return;
        };
        if let Err(error) = self
            .remote
            .post_each::<_, ()>(
                topology.directory_shard,
                "/shard/models/answer",
                &answer,
                Duration::from_secs(5),
            )
            .await
        {
            tracing::warn!(error = %error.with_causes(), "model listing not answered");
        }
    }

    async fn list_models(&self, ask: &Ask) -> Listing {
        self.stats.inc(&[("models", "listed")]);
        // Not the turns' cached provider: a listing right after a key
        // change must use the new key.
        match crate::providers::open(self, &ask.org, &ask.provider).await {
            Ok(Some(config)) => list(&self.drivers, &config).await,
            Ok(None) => Listing::Failed {
                reason: format!("the provider {} is gone", ask.provider),
            },
            Err(error) => Listing::Failed {
                reason: shorten(&error.to_string()),
            },
        }
    }

    fn draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }
}

/// Ask `config`'s vendor for its models.
async fn list(drivers: &DriverRegistry, config: &ProviderConfig) -> Listing {
    let models = match drivers.create_provider(config) {
        Ok(provider) => match provider.models().await {
            // A driver lists only its own vendor's address. Most servers that
            // stand in for a vendor list their models the OpenAI way.
            Ok(None) if config.base_url.is_some() => Ok(list_openai_compatible_models_best_effort(
                provider.endpoint(),
            )
            .await
            .map(|models| normalize_and_enrich(&config.provider_type, models))),
            models => models,
        },
        Err(error) => Err(error),
    };
    match models {
        Ok(Some(models)) => Listing::Listed {
            models: models
                .into_iter()
                .take(MAX_MODELS)
                .map(ListedModel::from)
                .collect(),
        },
        Ok(None) => Listing::Unsupported,
        Err(error) => Listing::Failed {
            reason: shorten(&redact(error.to_string(), config)),
        },
    }
}

/// `text` without the values `config` calls its vendor with.
fn redact(mut text: String, config: &ProviderConfig) -> String {
    let fields =
        everruns_contracts::credential_schema::parse_credential_document(config.api_key.as_deref());
    let mut values: Vec<&str> = config
        .api_key
        .as_deref()
        .into_iter()
        .chain(fields.values().map(String::as_str))
        .chain(
            config
                .request_options
                .headers
                .iter()
                .map(|header| header.value.as_str()),
        )
        .map(str::trim)
        // A short value (a flag, a region) is no secret, and blanking it
        // would garble the message.
        .filter(|value| value.len() >= 8)
        .collect();
    // The longest first, so a value inside another leaves no remainder.
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    for value in values {
        text = text.replace(value, "[redacted]");
    }
    text
}

fn shorten(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::driver_registry::{
        BoxedChatDriver, ChatDriver, DiscoveredModel, LlmCallConfig, LlmResponseStream, Message,
    };
    use everruns_contracts::provider::DriverId;
    use everruns_contracts::runtime_provider::ProviderEndpoint;

    fn ask() -> Ask {
        Ask {
            org: "shop".into(),
            provider: "openai".into(),
        }
    }

    #[tokio::test]
    async fn an_executor_answers_the_caller_that_asked() {
        let listings = Listings::default();
        let answered = async {
            for _ in 0..2 {
                let ticket = listings.take(Duration::from_secs(5)).await.unwrap();
                let listing = Listing::Failed {
                    reason: ticket.ask.provider.clone(),
                };
                listings.answer(Answer {
                    id: ticket.id,
                    listing,
                });
            }
        };
        let other = Ask {
            provider: "other".into(),
            ..ask()
        };
        let (first, second, ()) = tokio::join!(
            listings.ask(ask(), Duration::from_secs(5)),
            listings.ask(other, Duration::from_secs(5)),
            answered
        );
        let failed = |reason: &str| Listing::Failed {
            reason: reason.into(),
        };
        assert_eq!((first, second), (failed("openai"), failed("other")));
    }

    #[tokio::test(start_paused = true)]
    async fn a_listing_nobody_takes_ends_and_leaves_nothing_behind() {
        let listings = Listings::default();
        assert_eq!(listings.ask(ask(), WAIT).await, Listing::Unanswered);
        assert!(listings.take(POLL).await.is_none());
        assert!(listings.open.lock().answers.is_empty());
    }

    struct Vendor(Result<Option<Vec<&'static str>>, &'static str>);

    #[async_trait::async_trait]
    impl ChatDriver for Vendor {
        async fn chat_completion_stream(
            &self,
            _: &ProviderEndpoint,
            _: Vec<Message>,
            _: &LlmCallConfig,
        ) -> everruns_contracts::Result<LlmResponseStream> {
            unreachable!("a listing calls no model")
        }

        async fn list_models(
            &self,
            _: &ProviderEndpoint,
        ) -> everruns_contracts::Result<Option<Vec<DiscoveredModel>>> {
            match &self.0 {
                Ok(models) => Ok(models.as_ref().map(|ids| {
                    ids.iter()
                        .map(|id| DiscoveredModel {
                            model_id: (*id).into(),
                            display_name: None,
                            created_at: None,
                            owned_by: None,
                            capabilities: Vec::new(),
                            discovered_profile: None,
                        })
                        .collect()
                })),
                Err(reason) => Err(everruns::hosting::services::AgentLoopError::llm(*reason)),
            }
        }
    }

    async fn listed(vendor: fn() -> Vendor) -> Listing {
        let mut drivers = DriverRegistry::new();
        drivers.register_external("vendor", move |_| Box::new(vendor()) as BoxedChatDriver);
        let mut config = ProviderConfig::new(DriverId::external("vendor"));
        config.api_key =
            Some(r#"{"access_key":"access-value-1","secret_key":"secret-value-2"}"#.into());
        list(&drivers, &config).await
    }

    #[tokio::test]
    async fn a_listing_has_the_vendors_models_or_says_it_cannot() {
        let Listing::Listed { models } = listed(|| Vendor(Ok(Some(vec!["m-1"])))).await else {
            panic!("no listing");
        };
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "m-1");
        assert_eq!(listed(|| Vendor(Ok(None))).await, Listing::Unsupported);
    }

    #[tokio::test]
    async fn a_vendors_error_never_repeats_the_key() {
        let Listing::Failed { reason } =
            listed(|| Vendor(Err("401: bad key access-value-1 / secret-value-2"))).await
        else {
            panic!("no failure");
        };
        assert!(reason.contains("401"), "{reason}");
        assert!(!reason.contains("-value-"), "{reason}");
    }
}
