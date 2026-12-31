// Slack on the channel host against a real database: verifying and reading
// events, binding a conversation once under the keys Slack sessions always
// had, pane controls, the relevance policy, the per-turn plan, and the
// backfill that binds conversations started before the host.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::runtime::channel::{
    ChannelDeliveryAdapter, ChannelError, DeliveryContext, DeliveryResult, DeliveryTarget,
    OutboundChannelMessage,
};
use everruns_contracts::runtime::channel_driver::{ChannelRequest, ChannelResponse};
use everruns_contracts::typed_id::{PrincipalId, SessionId};
use everruns_core::DEFAULT_ORG_ID;
use everruns_core::channel::SessionBinding;
use everruns_core::channel_runtime::{
    ChannelStore, DeliveryOptions, ResolvedChannel, TurnDeliveryPlanner,
};
use everruns_core::host::{TurnBackend, TurnRequest, TurnTicket};
use serde_json::{Value, json};
use uuid::Uuid;

use super::approvals::SLACK_APPROVAL_HINT;
use super::events::SlackState;
use super::events::tests_support::{make_signature, test_config};
use super::host::SlackTurnPlanner;
use crate::channels::host::PgChannelStore;
use crate::domains::agent_channels::ingress::{IngressChannel, IngressContext, row_to_ingress};
use crate::domains::agent_channels::record::slack_channel::{
    SlackChannelConfig, SlackResponsePolicy,
};
use crate::live_updates::event_delivery::EventDelivery;
use crate::storage::{CreateAgentChannelRow, StorageBackend};

/// Starts nothing: a started turn never ends.
#[derive(Default)]
struct IdleRunner {
    started: Mutex<Vec<SessionId>>,
}

#[async_trait]
impl TurnBackend for IdleRunner {
    async fn start_turn(
        &self,
        request: TurnRequest,
    ) -> everruns_contracts::error::Result<TurnTicket> {
        self.started.lock().unwrap().push(request.session_id);
        Ok(TurnTicket::new(
            request.session_id,
            request.turn_id,
            std::future::pending(),
        ))
    }

    async fn cancel(&self, _session_id: SessionId) -> everruns_contracts::error::Result<bool> {
        Ok(false)
    }

    async fn is_running(&self, _session_id: SessionId) -> bool {
        false
    }

    async fn active_count(&self) -> usize {
        0
    }
}

/// Never reaches Slack.
struct Silent;

#[async_trait]
impl ChannelDeliveryAdapter for Silent {
    fn platform(&self) -> &str {
        "slack"
    }

    async fn deliver(
        &self,
        _message: &OutboundChannelMessage,
        _context: &DeliveryContext,
    ) -> DeliveryResult {
        DeliveryResult::Ok
    }

    async fn send_ack(
        &self,
        _thread_ref: &str,
        _text: &str,
        _context: &DeliveryContext,
    ) -> DeliveryResult {
        DeliveryResult::Ok
    }
}

const SECRET: &str = "secret";

/// A channel installed in workspace `T1`: its senders' identities are
/// scoped to that workspace.
pub(crate) fn slack_config(binding: SessionBinding) -> SlackChannelConfig {
    SlackChannelConfig {
        team_id: Some("T1".into()),
        ..test_config(binding)
    }
}

pub(crate) struct Slack {
    pub(crate) db: Arc<StorageBackend>,
    pub(crate) state: SlackState,
    pub(crate) context: IngressContext,
    pub(crate) channel: IngressChannel,
    runner: Arc<IdleRunner>,
}

impl Slack {
    pub(crate) async fn new(config: SlackChannelConfig) -> Self {
        let db = Arc::new(StorageBackend::test_database());
        let harness = Uuid::now_v7();
        db.create_test_harness(DEFAULT_ORG_ID, harness).await;
        let agent = db.create_test_agent(DEFAULT_ORG_ID, Uuid::now_v7()).await;
        sqlx::query("UPDATE agents SET harness_id = $1 WHERE id = $2")
            .bind(harness)
            .bind(agent)
            .execute(db.database().pool())
            .await
            .expect("move agent to the test harness");
        let row = db
            .create_agent_channel(
                DEFAULT_ORG_ID,
                CreateAgentChannelRow {
                    agent_id: agent,
                    public_id: format!("appchan_{}", Uuid::now_v7().simple()),
                    channel_type: "slack".into(),
                    channel_config: serde_json::to_value(&config).unwrap(),
                    channel_config_encrypted: None,
                    auth: None,
                    auth_encrypted: None,
                    enabled: true,
                    status: "live".into(),
                    actor_id: None,
                    owner_principal_id: PrincipalId::from_seed(1).uuid(),
                    resolved_owner_user_id: None,
                },
            )
            .await
            .expect("create channel");
        let (context, channel) = row_to_ingress(None, row).expect("ingress");
        let runner = Arc::new(IdleRunner::default());
        let mut state = SlackState::new(
            db.clone(),
            None,
            runner.clone(),
            EventDelivery::in_memory(),
            "https://example.com/api".into(),
        );
        state.delivery_adapter = Arc::new(Silent);
        // Display names come from Slack; the tests' senders are known.
        for user in ["U1", "U2"] {
            state.user_name_cache.insert(
                super::provider::cache_key(&channel.public_id.to_string(), &config.bot_token, user),
                Some(format!("Person {user}")),
            );
        }
        let state = state.with_channel_host();
        Self {
            db,
            state,
            context,
            channel,
            runner,
        }
    }

    fn resolved(&self) -> ResolvedChannel {
        self.state
            .channels
            .as_ref()
            .unwrap()
            .resolver
            .channel(&self.context, &self.channel)
            .expect("a Slack channel runs on the host")
    }

    fn signed(&self, body: &Value, secret: &str) -> ChannelRequest {
        let body = body.to_string();
        let timestamp = chrono::Utc::now().timestamp().to_string();
        ChannelRequest {
            path: String::new(),
            headers: [
                ("x-slack-request-timestamp".to_string(), timestamp.clone()),
                (
                    "x-slack-signature".to_string(),
                    make_signature(secret, &timestamp, &body),
                ),
            ]
            .into_iter()
            .collect(),
            body: body.into_bytes(),
        }
    }

    pub(crate) async fn send(&self, body: Value) -> Result<ChannelResponse, ChannelError> {
        let request = self.signed(&body, SECRET);
        self.state
            .channels
            .as_ref()
            .unwrap()
            .host
            .try_handle(&self.resolved(), &request)
            .await
    }

    pub(crate) async fn bound(&self, key: &str) -> Option<String> {
        PgChannelStore::new(self.db.clone())
            .session_for(&self.channel.internal_id.to_string(), key)
            .await
            .unwrap()
    }

    pub(crate) async fn bindings(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM channel_bindings WHERE channel_id = $1")
            .bind(self.channel.internal_id)
            .fetch_one(self.db.database().pool())
            .await
            .unwrap()
    }

    async fn title(&self, session: &str) -> Option<String> {
        self.db
            .get_session(DEFAULT_ORG_ID, session.parse().unwrap())
            .await
            .unwrap()
            .unwrap()
            .title
    }
}

pub(crate) fn message(channel: &str, ts: &str, thread_ts: Option<&str>) -> Value {
    json!({
        "type": "event_callback",
        "event_id": "event-fixture",
        "team_id": "T1",
        "event": {
            "type": "message",
            "text": "Plan my trip",
            "user": "U1",
            "channel": channel,
            "ts": ts,
            "thread_ts": thread_ts,
        }
    })
}

fn pane_message(ts: &str) -> Value {
    let mut body = message("D1", ts, None);
    body["event"]["channel_type"] = json!("im");
    body
}

fn pane_event(event_type: &str, ts: &str, extra: Value) -> Value {
    let mut thread = json!({ "channel_id": "D1", "thread_ts": ts });
    if let (Some(thread), Some(extra)) = (thread.as_object_mut(), extra.as_object()) {
        thread.extend(extra.clone());
    }
    json!({
        "type": "event_callback",
        "event_id": "event-fixture",
        "team_id": "T1",
        "event": { "type": event_type, "user": "U1", "assistant_thread": thread }
    })
}

pub(crate) fn session_of(response: &ChannelResponse) -> String {
    response.body["session_id"]
        .as_str()
        .expect("the message started a session")
        .to_string()
}

#[tokio::test]
async fn a_thread_message_starts_one_session_and_a_retry_starts_nothing() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let response = slack.send(message("C1", "1.0", None)).await.unwrap();
    let session = session_of(&response);
    assert_eq!(response.body["created"], true);
    // The key is the routing tag Slack sessions always carried.
    assert_eq!(slack.bound("slack:thread:1.0").await, Some(session.clone()));

    let retry = slack.send(message("C1", "1.0", None)).await.unwrap();
    assert_eq!(retry.body["duplicate"], true);
    assert_eq!(slack.runner.started.lock().unwrap().len(), 1);

    // The session can draw approval cards, and the sender joined it.
    let row = slack
        .db
        .get_session(DEFAULT_ORG_ID, session.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.hints.unwrap()[SLACK_APPROVAL_HINT], true);
    let thread = slack
        .db
        .get_session_key_value(row.id.uuid(), everruns_core::channel::THREAD_CONTEXT_KV_KEY)
        .await
        .unwrap()
        .and_then(|row| everruns_core::channel::decode_thread_context(&row.value))
        .expect("the sender is on the thread");
    assert_eq!(thread.participant_count(), 1);
}

#[tokio::test]
async fn a_reply_in_the_thread_continues_its_session() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let first = session_of(&slack.send(message("C1", "1.0", None)).await.unwrap());
    let reply = slack.send(message("C1", "2.0", Some("1.0"))).await.unwrap();
    assert_eq!(session_of(&reply), first);
    assert_eq!(reply.body["created"], false);
    assert_eq!(slack.bindings().await, 1);
}

#[tokio::test]
async fn the_pane_is_one_thread_whatever_the_channel_binds() {
    let mut config = slack_config(SessionBinding::Conversation);
    config.agent_surface_enabled = true;
    let slack = Slack::new(config).await;
    let pane = session_of(&slack.send(pane_message("1.0")).await.unwrap());
    assert_eq!(slack.bound("slack:thread:1.0").await, Some(pane));
    let channel = session_of(&slack.send(message("C1", "2.0", None)).await.unwrap());
    assert_eq!(slack.bound("slack:channel:C1").await, Some(channel));
}

#[tokio::test]
async fn a_rename_in_the_pane_becomes_the_session_title() {
    let mut config = slack_config(SessionBinding::Thread);
    config.agent_surface_enabled = true;
    let slack = Slack::new(config).await;
    let session = session_of(&slack.send(pane_message("1.0")).await.unwrap());

    slack
        .send(pane_event(
            "agent_session_title_changed",
            "1.0",
            json!({ "title": "  Trip to Lisbon  " }),
        ))
        .await
        .unwrap();
    assert_eq!(
        slack.title(&session).await.as_deref(),
        Some("Trip to Lisbon")
    );

    // A blank rename, and one for a thread this channel never saw, change
    // nothing and start nothing.
    slack
        .send(pane_event(
            "agent_session_title_changed",
            "1.0",
            json!({ "title": " " }),
        ))
        .await
        .unwrap();
    slack
        .send(pane_event(
            "agent_session_title_changed",
            "9.0",
            json!({ "title": "Elsewhere" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        slack.title(&session).await.as_deref(),
        Some("Trip to Lisbon")
    );
    assert_eq!(slack.bindings().await, 1);
}

#[tokio::test]
async fn where_the_user_looks_is_kept_without_an_event() {
    let mut config = slack_config(SessionBinding::Thread);
    config.agent_surface_enabled = true;
    let slack = Slack::new(config).await;
    let session: SessionId = session_of(&slack.send(pane_message("1.0")).await.unwrap())
        .parse()
        .unwrap();

    slack
        .send(pane_event(
            "app_context_changed",
            "1.0",
            json!({ "context": { "channel_id": "C_ELSEWHERE", "team_id": "T1" } }),
        ))
        .await
        .unwrap();
    let thread = slack
        .db
        .get_session_key_value(
            session.uuid(),
            everruns_core::channel::THREAD_CONTEXT_KV_KEY,
        )
        .await
        .unwrap()
        .and_then(|row| everruns_core::channel::decode_thread_context(&row.value))
        .expect("the view is kept");
    let view = thread.current_view.clone().expect("the reported place");
    assert_eq!(view.channel_id.as_deref(), Some("C_ELSEWHERE"));
    assert_eq!(thread.participant_count(), 1, "participants survive");
}

#[tokio::test]
async fn bots_and_other_workspaces_start_nothing() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;

    // THREAT[TM-SLACK-002]: never answer a bot, ours included.
    let mut bot = message("C1", "1.0", None);
    bot["event"]["bot_id"] = json!("B1");
    let mut elsewhere = message("C1", "2.0", None);
    elsewhere["team_id"] = json!("T_OTHER");
    let mut join = message("C1", "3.0", None);
    join["event"]["subtype"] = json!("channel_join");
    for body in [bot, join] {
        let response = slack.send(body).await.unwrap();
        assert!(response.body.get("session_id").is_none());
    }
    // A valid app signature cannot authorize another workspace's installation.
    assert!(matches!(
        slack.send(elsewhere).await,
        Err(ChannelError::Unauthorized(_))
    ));
    assert_eq!(slack.bindings().await, 0);
    assert!(slack.runner.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_binding_slack_does_not_offer_starts_nothing() {
    // Stored before writes rejected it: one shared session would hand one
    // person's conversation to everyone in the channel.
    let slack = Slack::new(slack_config(SessionBinding::Shared)).await;
    let response = slack.send(message("C1", "1.0", None)).await.unwrap();
    assert!(response.body.get("session_id").is_none());
    assert_eq!(slack.bindings().await, 0);
}

#[tokio::test]
async fn a_forged_request_is_refused() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let request = slack.signed(&message("C1", "1.0", None), "not-the-secret");
    let error = slack
        .state
        .channels
        .as_ref()
        .unwrap()
        .host
        .try_handle(&slack.resolved(), &request)
        .await
        .unwrap_err();
    assert!(matches!(error, ChannelError::Unauthorized(_)));
    assert_eq!(slack.bindings().await, 0);
}

#[tokio::test]
async fn the_url_check_gets_its_challenge_back() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let response = slack
        .send(json!({ "type": "url_verification", "challenge": "c-123" }))
        .await
        .unwrap();
    assert_eq!(response.body["challenge"], "c-123");
}

#[tokio::test]
async fn mentions_only_lets_an_unmentioned_message_pass_by() {
    let mut config = slack_config(SessionBinding::Thread);
    config.response_policy = SlackResponsePolicy::MentionsOnly;
    let slack = Slack::new(config).await;
    let response = slack.send(message("C1", "1.0", None)).await.unwrap();
    assert!(response.body.get("session_id").is_none());
    assert_eq!(slack.bindings().await, 0);

    let mut mention = message("C1", "2.0", None);
    mention["event"]["type"] = json!("app_mention");
    session_of(&slack.send(mention).await.unwrap());
    assert_eq!(slack.bindings().await, 1);
}

/// One channel @-mention as Slack delivers it: a `message` event from the
/// `message.channels` subscription and an `app_mention`, both under one `ts`.
fn mention(event_type: &str, ts: &str) -> Value {
    let mut body = message("C1", ts, None);
    body["event"]["type"] = json!(event_type);
    body["event"]["text"] = json!("<@UBOT> run your first check");
    body
}

async fn slack_with_policy(policy: SlackResponsePolicy) -> Slack {
    let mut config = slack_config(SessionBinding::Conversation);
    config.response_policy = policy;
    let slack = Slack::new(config).await;
    slack.state.bot_user_cache.insert(
        super::provider::cache_key(&slack.channel.public_id.to_string(), "xoxb-token", "bot"),
        Some("UBOT".to_string()),
    );
    slack
}

#[tokio::test]
async fn a_mention_is_answered_once_whichever_of_its_two_events_comes_first() {
    for policy in [
        SlackResponsePolicy::MentionsOnly,
        SlackResponsePolicy::RelevantMessages,
        SlackResponsePolicy::AllMessages,
    ] {
        for order in [["message", "app_mention"], ["app_mention", "message"]] {
            let slack = slack_with_policy(policy).await;
            let first = slack.send(mention(order[0], "1.0")).await.unwrap();
            session_of(&first);
            let second = slack.send(mention(order[1], "1.0")).await.unwrap();
            assert_eq!(second.body["duplicate"], true, "{policy:?} {order:?}");
            assert_eq!(slack.bindings().await, 1, "{policy:?} {order:?}");
            assert_eq!(
                slack.runner.started.lock().unwrap().len(),
                1,
                "{policy:?} {order:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_declined_message_event_does_not_swallow_its_app_mention() {
    // Without a bot user to match, the `message` half is declined; the
    // `app_mention` that follows under the same `ts` must still be answered.
    let slack = slack_with_policy(SlackResponsePolicy::MentionsOnly).await;
    let mut plain = mention("message", "1.0");
    plain["event"]["text"] = json!("<@USOMEONE> run your first check");
    let declined = slack.send(plain).await.unwrap();
    assert!(declined.body.get("session_id").is_none());
    let mut app_mention = mention("app_mention", "1.0");
    app_mention["event"]["text"] = json!("<@USOMEONE> run your first check");
    session_of(&slack.send(app_mention.clone()).await.unwrap());
    // A real platform retry of the admitted event is still dropped.
    let retry = slack.send(app_mention).await.unwrap();
    assert_eq!(retry.body["duplicate"], true);
    assert_eq!(slack.runner.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_same_ts_in_another_channel_is_not_a_retry() {
    let slack = Slack::new(slack_config(SessionBinding::Conversation)).await;
    session_of(&slack.send(message("C1", "1.0", None)).await.unwrap());
    session_of(&slack.send(message("C2", "1.0", None)).await.unwrap());
    assert_eq!(slack.runner.started.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_pane_turn_streams_and_a_channel_turn_does_not() {
    let mut config = slack_config(SessionBinding::Thread);
    config.agent_surface_enabled = true;
    let slack = Slack::new(config.clone()).await;
    let session = session_of(&slack.send(pane_message("1.0")).await.unwrap());
    let planner = SlackTurnPlanner::new(slack.state.clone(), DEFAULT_ORG_ID, config);

    let mut pane = DeliveryTarget::new("D1", "1.0");
    pane.extra.insert("slack_surface".into(), "pane".into());
    let (_, options) = planner
        .plan(&session, &pane, DeliveryOptions::default())
        .await;
    assert!(options.stream && options.agent_surface);

    let mut channel = DeliveryTarget::new("C1", "2.0");
    channel
        .extra
        .insert("slack_surface".into(), "channel".into());
    let (_, options) = planner
        .plan(&session, &channel, DeliveryOptions::default())
        .await;
    assert!(!options.stream && !options.agent_surface);
    assert!(options.replies);
}

/// Sessions the tag lookup created before the host, tagged as it tagged them.
async fn tagged_session(slack: &Slack, owner: PrincipalId, tags: &[String]) -> SessionId {
    crate::domains::sessions::SessionService::new(slack.db.clone())
        .create_from_channel(
            &everruns_core::Caller::internal(DEFAULT_ORG_ID),
            slack.context.harness_id.uuid(),
            Some(slack.context.agent_internal_id),
            slack.context.agent_id,
            Some(slack.channel.internal_id),
            None,
            owner,
            None,
            crate::domains::sessions::record::SessionSource::Slack,
            crate::domains::sessions::types::CreateSessionRequest {
                tags: tags.to_vec(),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn existing_slack_conversations_keep_their_session() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let endpoint = format!("slack:endpoint:{}", slack.channel.public_id);
    let owner = slack.context.owner_principal_id;
    let thread = tagged_session(
        &slack,
        owner,
        &[endpoint.clone(), "slack:thread:1.0".into()],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    tagged_session(
        &slack,
        owner,
        &[endpoint.clone(), "slack:thread:1.0".into()],
    )
    .await;
    let user = tagged_session(&slack, owner, &[endpoint.clone(), "slack:user:U1".into()]).await;
    // Another owner's session, and one without this channel's endpoint tag,
    // were never this channel's conversations.
    let stranger = crate::domains::users::PrincipalService::new(slack.db.clone())
        .ensure_external_actor_principal(
            DEFAULT_ORG_ID,
            &everruns_core::ExternalActor {
                actor_id: "U_STRANGER".into(),
                actor_name: None,
                source: "slack".into(),
                metadata: Some([("team_id".to_string(), "T1".to_string())].into()),
            },
        )
        .await
        .unwrap();
    tagged_session(&slack, stranger.id, &[endpoint, "slack:channel:C1".into()]).await;
    tagged_session(&slack, owner, &["slack:channel:C2".into()]).await;

    crate::storage::test_database::apply_historical_channel_bindings(
        slack.db.database().pool(),
        include_str!("../../../migrations/legacy/217_slack_channel_bindings.sql"),
    )
    .await;

    assert_eq!(
        slack.bound("slack:thread:1.0").await,
        Some(thread.to_string())
    );
    assert_eq!(slack.bound("slack:user:U1").await, Some(user.to_string()));
    assert_eq!(slack.bound("slack:channel:C1").await, None);
    assert_eq!(slack.bound("slack:channel:C2").await, None);

    // The host continues the bound thread instead of starting over.
    let reply = slack.send(message("C1", "2.0", Some("1.0"))).await.unwrap();
    assert_eq!(session_of(&reply), thread.to_string());
}

#[tokio::test]
async fn a_top_level_dm_is_answered_in_the_dm_and_a_thread_keeps_its_thread() {
    let slack = Slack::new(slack_config(SessionBinding::Requester)).await;
    let inline = |body: Value| {
        let slack = &slack;
        async move {
            let session = session_of(&slack.send(body).await.unwrap());
            let input = slack
                .db
                .latest_input_message_event_since(session.parse().unwrap(), 0)
                .await
                .unwrap()
                .expect("the message was recorded");
            input.data["message"]["metadata"]["slack_reply_inline"] == true
        }
    };
    assert!(inline(pane_message("1.0")).await, "top-level DM");
    let mut threaded = pane_message("2.0");
    threaded["event"]["thread_ts"] = json!("1.0");
    assert!(!inline(threaded).await, "a reply inside a DM thread");
    assert!(
        !inline(message("C1", "3.0", None)).await,
        "a channel message"
    );
}

/// THREAT[TM-AUTHZ-031]: what an agent with things of the person's own reads
/// for them in their DM stays out of the channels they also write in.
#[tokio::test]
async fn a_personal_agent_keeps_the_dm_apart_from_channels() {
    let slack = Slack::new(slack_config(SessionBinding::Requester)).await;
    let session = async |body: Value| session_of(&slack.send(body).await.unwrap());
    // Any other `per_user` agent has one session per person, as before.
    let everywhere = session(pane_message("1.0")).await;
    assert_eq!(session(message("C1", "2.0", None)).await, everywhere);

    slack
        .db
        .set_agent_capabilities(
            slack.context.agent_internal_id,
            vec![("self_setup".into(), 0, json!({}))],
        )
        .await
        .unwrap();
    assert_eq!(session(pane_message("3.0")).await, everywhere);
    let asked = session(message("C1", "4.0", None)).await;
    assert_ne!(asked, everywhere);
    assert_eq!(session(message("C1", "5.0", Some("4.0"))).await, asked);
    assert_eq!(slack.bound("slack:thread:4.0").await, Some(asked));
}

fn reaction(event_type: &str, user: &str, ts: &str, name: &str) -> Value {
    json!({
        "type": "event_callback",
        "event_id": "event-fixture",
        "team_id": "T1",
        "event": {
            "type": event_type,
            "user": user,
            "reaction": name,
            "item": { "type": "message", "channel": "C1", "ts": ts },
        }
    })
}

#[tokio::test]
async fn a_slack_reaction_reaches_the_message_it_is_on() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    slack.state.bot_user_cache.insert(
        super::provider::cache_key(&slack.channel.public_id.to_string(), "xoxb-token", "bot"),
        Some("UBOT".to_string()),
    );
    let session = session_of(&slack.send(message("C1", "1.0", None)).await.unwrap());
    let session_uuid = session.parse::<SessionId>().unwrap().uuid();

    // A message the host never saw, and the bot's own reaction, are ignored.
    let unknown = slack
        .send(reaction("reaction_added", "U2", "9.9", "eyes"))
        .await
        .unwrap();
    assert!(unknown.body.get("session_id").is_none());
    slack
        .send(reaction("reaction_added", "UBOT", "1.0", "eyes"))
        .await
        .unwrap();
    assert!(
        slack
            .db
            .list_reaction_events(session_uuid)
            .await
            .unwrap()
            .is_empty()
    );

    let added = slack
        .send(reaction("reaction_added", "U2", "1.0", "+1::skin-tone-2"))
        .await
        .unwrap();
    assert_eq!(added.body["session_id"], session);
    slack
        .send(reaction("reaction_removed", "U2", "1.0", "thumbsup"))
        .await
        .unwrap();

    let events = slack.db.list_reaction_events(session_uuid).await.unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].event_type, "message.reaction.added");
    assert_eq!(events[0].data["emoji"], "👍");
    assert_eq!(events[0].data["actor"]["id"], "slack:U2");
    assert_eq!(events[0].data["actor"]["name"], "Person U2");
    assert_eq!(events[0].data["source"], "slack");
    assert_eq!(events[1].event_type, "message.reaction.removed");
}

// Edits are new inputs in the original conversation, with their own retry key.
#[tokio::test]
async fn edited_slack_messages_continue_the_session_and_deduplicate_each_revision() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let first = session_of(&slack.send(message("C1", "1.0", None)).await.unwrap());
    let edit = |id: &str, text: &str| {
        json!({
            "type": "event_callback", "event_id": id, "team_id": "T1",
            "event": {"type": "message", "subtype": "message_changed", "channel": "C1",
                "message": {"type": "message", "user": "U1", "ts": "1.0", "text": text},
                "previous_message": {"type": "message", "user": "U1", "ts": "1.0", "text": "Plan my trip"}}
        })
    };
    let changed = edit("EvEdit1", "Actually, book a train");
    assert_eq!(
        session_of(&slack.send(changed.clone()).await.unwrap()),
        first
    );
    let input = slack
        .db
        .latest_input_message_event_since(first.parse().unwrap(), 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(input.data["message"]["metadata"]["slack_edited"], true);
    assert!(input.data.to_string().contains("Actually, book a train"));
    assert_eq!(slack.send(changed).await.unwrap().body["duplicate"], true);
    assert_eq!(
        session_of(
            &slack
                .send(edit("EvEdit2", "Take the evening train"))
                .await
                .unwrap()
        ),
        first
    );
    assert_eq!(slack.bindings().await, 1);

    let mut bot = edit("EvBot", "A bot's edit");
    bot["event"]["message"]["bot_id"] = json!("B1");
    slack.send(bot).await.unwrap();
    let input = slack
        .db
        .latest_input_message_event_since(first.parse().unwrap(), 0)
        .await
        .unwrap()
        .unwrap();
    assert!(!input.data.to_string().contains("A bot's edit"));
}

#[tokio::test]
async fn slack_display_updates_do_not_start_a_session() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    slack.send(json!({
        "type": "event_callback", "event_id": "EvUnfurl", "team_id": "T1",
        "event": {"type": "message", "subtype": "message_changed", "channel": "C1",
            "message": {"type": "message", "user": "U1", "ts": "1.0", "text": "https://example.com",
                "attachments": [{"text": "Link preview"}]},
            "previous_message": {"type": "message", "user": "U1", "ts": "1.0", "text": "https://example.com"}}
    })).await.unwrap();
    assert_eq!(slack.bindings().await, 0);
    assert!(slack.runner.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_thread_reply_edit_keeps_its_original_routing_and_timestamp() {
    let slack = Slack::new(slack_config(SessionBinding::Thread)).await;
    let session = session_of(&slack.send(message("C1", "1.0", None)).await.unwrap());
    slack.send(message("C1", "2.0", Some("1.0"))).await.unwrap();
    let response = slack.send(json!({
        "type": "event_callback", "event_id": "EvReplyEdit", "team_id": "T1",
        "event": {"type": "message", "subtype": "message_changed", "channel": "C1", "ts": "3.0",
            "message": {"type": "message", "user": "U1", "ts": "2.0", "thread_ts": "1.0", "text": "New instruction"}}
    })).await.unwrap();
    assert_eq!(session_of(&response), session);
    let input = slack
        .db
        .latest_input_message_event_since(session.parse().unwrap(), 0)
        .await
        .unwrap()
        .unwrap();
    let metadata = &input.data["message"]["metadata"];
    assert_eq!(metadata["slack_ts"], "2.0");
    assert_eq!(metadata["slack_thread_ts"], "1.0");
    assert_eq!(metadata["slack_edited"], true);
    assert_eq!(slack.bindings().await, 1);
}
