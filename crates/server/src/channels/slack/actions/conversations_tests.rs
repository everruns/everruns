//! Work threads of a coordinated Slack channel post through the
//! coordinator's channel, only into conversations it heard.

use super::tests::Fixture;
use super::*;
use everruns_contracts::runtime::channel::DeliveryTarget;
use everruns_contracts::runtime::channel_conversation::{ConversationRecord, conversation_key};
use everruns_contracts::typed_id::MessageId;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

struct Channel {
    fixture: Fixture,
    agent: uuid::Uuid,
    channel: uuid::Uuid,
    coordinator: SessionId,
}

async fn coordinated(strategy: &str) -> Channel {
    let fixture = Fixture::new();
    let (agent, channel, _) = fixture.seed_channel(1, "slack", "xoxb-endpoint").await;
    fixture
        .db
        .update_channel_by_id(
            channel,
            crate::storage::UpdateChannelByIdRow {
                channel_config: Some(json!({
                    "signing_secret": "s",
                    "bot_token": "xoxb-endpoint",
                    "session_strategy": strategy,
                })),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let coordinator = fixture
        .seed_session(1, Some(agent), Some(channel), vec![])
        .await;
    Channel {
        fixture,
        agent,
        channel,
        coordinator,
    }
}

impl Channel {
    /// A Slack message the coordinator received in `thread`.
    async fn heard(&self, thread: &str) {
        let target = serde_json::to_value(DeliveryTarget::new("C1", thread)).unwrap();
        self.fixture
            .db
            .record_channel_input_target(
                self.coordinator.uuid(),
                &MessageId::new().to_string(),
                self.channel,
                Some(&format!("C1:{thread}")),
                thread,
                &target,
            )
            .await
            .unwrap();
    }

    /// A thread the coordinator starts now.
    async fn start_thread(&self, title: &str) -> SessionId {
        let thread = self
            .fixture
            .seed_session(1, Some(self.agent), None, vec![])
            .await;
        sqlx::query("UPDATE sessions SET parent_session_id = $1, title = $2 WHERE id = $3")
            .bind(self.coordinator.uuid())
            .bind(title)
            .bind(thread.uuid())
            .execute(self.fixture.db.pool())
            .await
            .unwrap();
        thread
    }

    async fn post(
        &self,
        session: SessionId,
        slack: &MockServer,
        reply_to: Option<&str>,
    ) -> Result<SlackActionOutcome, SlackActionError> {
        self.fixture
            .invoker(1, session)
            .with_api_base(slack.uri())
            .invoke(SlackAction::PostMessage {
                input_message_id: MessageId::new().to_string(),
                tool_call_id: "call-1".into(),
                text: "On it".into(),
                files: vec![],
                reply_to: reply_to.map(str::to_owned),
            })
            .await
    }

    async fn record(&self, thread: &str) -> ConversationRecord {
        let key = conversation_key("slack", &DeliveryTarget::new("C1", thread));
        serde_json::from_value(
            self.fixture
                .db
                .channel_conversation(self.channel, &key)
                .await
                .unwrap()
                .expect("conversation recorded"),
        )
        .unwrap()
    }
}

async fn slack_ok() -> MockServer {
    let slack = crate::channels::slack::events::tests_support::mock_provider().await;
    Mock::given(method("POST"))
        .and(path("/chat.postMessage"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"ts":"9.8"})))
        .mount(&slack)
        .await;
    slack
}

async fn posted(slack: &MockServer) -> Vec<Value> {
    crate::channels::slack::events::tests_support::provider_requests(slack)
        .await
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap())
        .collect()
}

#[tokio::test]
async fn a_new_thread_answers_where_its_coordinator_was_asked_and_takes_the_conversation() {
    let c = coordinated("coordinated").await;
    let slack = slack_ok().await;
    c.heard("3.4").await;
    let thread = c.start_thread("Fix CI").await;

    c.post(thread, &slack, None).await.unwrap();
    let payloads = posted(&slack).await;
    assert_eq!(payloads[0]["channel"], "C1");
    assert_eq!(payloads[0]["thread_ts"], "3.4");

    let record = c.record("3.4").await;
    assert_eq!(record.owner.as_deref(), Some(thread.to_string().as_str()));
    assert_eq!(record.work[0].title.as_deref(), Some("Fix CI"));
    assert_eq!(record.log.last().unwrap().text, "On it");
}

#[tokio::test]
async fn a_second_thread_in_the_same_conversation_labels_its_posts() {
    let c = coordinated("coordinated").await;
    let slack = slack_ok().await;
    c.heard("3.4").await;
    let first = c.start_thread("Fix CI").await;
    c.post(first, &slack, None).await.unwrap();
    let second = c.start_thread("Weekly report").await;
    c.post(second, &slack, Some("3.4")).await.unwrap();

    let payloads = posted(&slack).await;
    let text = payloads[1].to_string();
    assert!(text.contains("↳ Weekly report"), "{text}");
    assert!(!payloads[0].to_string().contains('↳'));
    let record = c.record("3.4").await;
    assert_eq!(record.owner.as_deref(), Some(second.to_string().as_str()));
    assert_eq!(record.work.len(), 2);
}

#[tokio::test]
async fn a_thread_cannot_post_top_level_or_where_the_coordinator_was_never_asked() {
    let c = coordinated("coordinated").await;
    let slack = slack_ok().await;
    c.heard("3.4").await;
    let thread = c.start_thread("Fix CI").await;
    for reply_to in ["channel", "7.7", "not-a-ts"] {
        let error = c
            .post(thread, &slack, Some(reply_to))
            .await
            .expect_err(reply_to);
        assert!(
            matches!(error, SlackActionError::InvalidArgument(_)),
            "{reply_to}: {error:?}"
        );
    }
    assert!(posted(&slack).await.is_empty());
}

#[tokio::test]
async fn a_coordinators_post_does_not_take_a_conversation_from_its_thread() {
    let c = coordinated("coordinated").await;
    let slack = slack_ok().await;
    c.heard("3.4").await;
    let thread = c.start_thread("Fix CI").await;
    c.post(thread, &slack, None).await.unwrap();
    c.post(c.coordinator, &slack, Some("3.4")).await.unwrap();
    let record = c.record("3.4").await;
    assert_eq!(record.owner.as_deref(), Some(thread.to_string().as_str()));
    assert_eq!(record.log.len(), 2);
}

#[tokio::test]
async fn threads_of_other_bindings_keep_their_own_slack() {
    let c = coordinated("per_channel").await;
    let slack = slack_ok().await;
    c.heard("3.4").await;
    let thread = c.start_thread("Fix CI").await;
    let error = c.post(thread, &slack, None).await.expect_err("no Slack");
    assert!(
        matches!(error, SlackActionError::NoSlackSession),
        "{error:?}"
    );
}
