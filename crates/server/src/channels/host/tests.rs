// The channel host's server plug-ins against a real database: the store's
// first-writer-wins binding, delivery keys and leases, the port's sessions,
// messages and events, and the host running on both.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::runtime::channel::{ControlAction, DeliveryTarget};
use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::{PrincipalId, SessionId};
use everruns_core::DEFAULT_ORG_ID;
use everruns_core::channel_runtime::{
    ChannelConfig, ChannelHost, ChannelResolver, ChannelScope, ChannelSessionPort, ChannelStore,
    NewChannelSession, PendingDelivery, ResolvedChannel, SendOutcome,
};
use everruns_core::host::{TurnBackend, TurnRequest, TurnTicket};
use futures::StreamExt;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::domains::agent_channels::ingress::row_to_ingress;
use crate::domains::messages::MessageService;
use crate::domains::sessions::SessionService;
use crate::domains::sessions::record::SessionSource;
use crate::live_updates::event_delivery::EventDelivery;
use crate::storage::{CreateAgentChannelRow, StorageBackend};

const LEASE: Duration = Duration::from_secs(60);

#[tokio::test]
async fn discord_gateway_ownership_is_fenced_and_reclaimed_after_expiry() {
    let fixture = Fixture::new("discord").await;
    let id = fixture.scope.channel.internal_id;
    let mut unsupported = fixture
        .db
        .get_ingress_channel_by_id(id)
        .await
        .unwrap()
        .unwrap();
    unsupported.channel_type = "future-unsupported-provider".into();
    assert!(row_to_ingress(None, unsupported).is_err());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    assert!(fixture.db.claim_discord_gateway(id, first).await.unwrap());
    assert!(!fixture.db.claim_discord_gateway(id, second).await.unwrap());
    assert!(fixture.db.claim_discord_gateway(id, first).await.unwrap());
    sqlx::query("UPDATE discord_gateway_leases SET expires_at=now()-interval '1 second' WHERE channel_id=$1")
        .bind(id).execute(fixture.db.pool()).await.unwrap();
    assert!(fixture.db.claim_discord_gateway(id, second).await.unwrap());
    assert!(!fixture.db.claim_discord_gateway(id, first).await.unwrap());
}

#[tokio::test]
async fn discord_gateway_messages_use_canonical_channel_sessions_and_dedup() {
    use everruns_contracts::runtime::channel::ChannelDriver;
    use everruns_integrations::discord_channel::{Discord, DiscordConfig};
    let config: DiscordConfig =
        serde_json::from_value(json!({"application_id":"10","guild_id":"20",
        "bot_user_id":"30","channel_id":"40","public_key":"00".repeat(32),"bot_token":"test-only"}))
        .unwrap();
    let fixture = Fixture::with_config("discord", serde_json::to_value(&config).unwrap()).await;
    let host = ChannelHost::builder(Arc::new(fixture.port.clone()))
        .store(Arc::new(fixture.store()))
        .build();
    let driver = Discord::new(fixture.name(), config);
    let body = json!({"id":"50","guild_id":"20","channel_id":"40","author":{"id":"60","username":"Person"},
        "content":"<@30> scoped hello", "mentions":[{"id":"30"}]});
    let verified = driver
        .gateway_dispatch("session", 1, "MESSAGE_CREATE", &body)
        .unwrap()
        .unwrap();
    let mut config = fixture.config();
    config.delivery.replies = false;
    let resolved = ResolvedChannel::messaging(config, Arc::new(verified));
    let first = host
        .try_handle(&resolved, &Default::default())
        .await
        .unwrap();
    let session_id: SessionId = first.body["session_id"].as_str().unwrap().parse().unwrap();
    let row = fixture
        .db
        .get_session(DEFAULT_ORG_ID, session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.source, "discord");
    assert_eq!(row.channel_id, Some(fixture.scope.channel.internal_id));
    let again = host
        .try_handle(&resolved, &Default::default())
        .await
        .unwrap();
    assert!(again.body.get("session_id").is_none());
    assert!(driver.receive(&Default::default()).await.is_err());
}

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

struct Fixture {
    db: Arc<StorageBackend>,
    scope: ServerChannelScope,
    runner: Arc<IdleRunner>,
    port: ServerChannelPort,
}

impl Fixture {
    async fn new(channel_type: &str) -> Self {
        Self::with_config(channel_type, json!({})).await
    }

    async fn with_config(channel_type: &str, channel_config: serde_json::Value) -> Self {
        Self::in_org(channel_type, channel_config, DEFAULT_ORG_ID).await
    }

    async fn in_org(channel_type: &str, channel_config: serde_json::Value, org: i64) -> Self {
        let db = Arc::new(StorageBackend::test_database());
        let harness = Uuid::now_v7();
        db.create_test_harness(org, harness).await;
        let agent = db.create_test_agent(org, Uuid::now_v7()).await;
        sqlx::query("UPDATE agents SET harness_id = $1 WHERE id = $2")
            .bind(harness)
            .bind(agent)
            .execute(db.database().pool())
            .await
            .expect("move agent to the test harness");
        let row = db
            .create_agent_channel(
                org,
                CreateAgentChannelRow {
                    agent_id: agent,
                    public_id: format!("appchan_{}", Uuid::now_v7().simple()),
                    channel_type: channel_type.into(),
                    channel_config,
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
        let port = ServerChannelPort::new(
            db.clone(),
            Arc::new(SessionService::new(db.clone())),
            Arc::new(MessageService::new(
                db.clone(),
                runner.clone(),
                EventDelivery::in_memory(),
            )),
        );
        Self {
            db,
            scope: ServerChannelScope::new(context, channel),
            runner,
            port,
        }
    }

    fn name(&self) -> String {
        self.scope.channel.internal_id.to_string()
    }

    fn config(&self) -> ChannelConfig {
        ChannelConfig {
            scope: ChannelScope::new(self.scope.clone()),
            ..ChannelConfig::new(self.name())
        }
    }

    fn store(&self) -> PgChannelStore {
        PgChannelStore::new(self.db.clone())
    }

    async fn session(&self) -> String {
        self.port
            .create_session(NewChannelSession {
                channel: self.config(),
                binding_key: Some("thread-1".into()),
                title: "Hello".into(),
                metadata: json!({}),
            })
            .await
            .expect("create session")
    }
}

#[tokio::test]
async fn binding_is_first_writer_wins_and_scoped_to_the_channel() {
    let fixture = Fixture::new("ag_ui").await;
    let store = fixture.store();
    let first = fixture.session().await;
    let second = fixture.session().await;
    let name = fixture.name();

    assert_eq!(store.session_for(&name, "thread-1").await.unwrap(), None);
    assert_eq!(store.bind(&name, "thread-1", &first).await.unwrap(), first);
    assert_eq!(store.bind(&name, "thread-1", &second).await.unwrap(), first);
    assert_eq!(
        store.session_for(&name, "thread-1").await.unwrap(),
        Some(first.clone())
    );

    // Another channel's key space is its own; a name that is no row has none.
    let other = Uuid::now_v7().to_string();
    assert_eq!(store.session_for(&other, "thread-1").await.unwrap(), None);
    assert_eq!(store.session_for("slack", "thread-1").await.unwrap(), None);
    assert!(store.bind("slack", "thread-1", &first).await.is_err());

    // A deleted session takes its binding with it.
    fixture
        .db
        .delete_session(DEFAULT_ORG_ID, first.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(store.session_for(&name, "thread-1").await.unwrap(), None);
}

#[tokio::test]
async fn a_delivery_key_is_new_once() {
    let fixture = Fixture::new("slack").await;
    let store = fixture.store();
    let name = fixture.name();
    assert!(store.first_sighting(&name, "C1:1.0").await.unwrap());
    assert!(!store.first_sighting(&name, "C1:1.0").await.unwrap());
    assert!(store.first_sighting(&name, "C1:2.0").await.unwrap());
}

#[tokio::test]
async fn pending_deliveries_are_leased_to_one_holder() {
    let fixture = Fixture::new("slack").await;
    let store = fixture.store();
    let session = fixture.session().await;
    let pending = PendingDelivery {
        channel: fixture.name(),
        session_id: session.clone(),
        input_message_id: "msg_1".into(),
        target: DeliveryTarget::new("C1", "1.0"),
        after_sequence: 7,
    };

    // Held by a live process: nobody else may take it.
    store.save_pending(&pending, "a", LEASE).await.unwrap();
    assert!(store.claim_pending("b", LEASE).await.unwrap().is_empty());

    // Released (its channel was unavailable): the next recovery takes it,
    // and then holds it.
    store.release_pending(&session, "msg_1", "b").await.unwrap();
    assert!(store.claim_pending("b", LEASE).await.unwrap().is_empty());
    store.release_pending(&session, "msg_1", "a").await.unwrap();
    let claimed = store.claim_pending("b", LEASE).await.unwrap();
    assert_eq!(claimed, vec![pending.clone()]);
    assert!(store.claim_pending("c", LEASE).await.unwrap().is_empty());

    // A lease that ran out is taken over.
    store
        .renew_pending(&session, "msg_1", "b", Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(store.claim_pending("c", LEASE).await.unwrap().len(), 1);

    store.clear_pending(&session, "msg_1").await.unwrap();
    assert!(
        store
            .renew_pending(&session, "msg_1", "c", Duration::ZERO)
            .await
            .is_err()
    );
    assert!(store.claim_pending("d", LEASE).await.unwrap().is_empty());
}

#[tokio::test]
async fn output_receipts_are_fenced_with_the_pending_delivery_and_removed_on_completion() {
    use everruns_core::channel_runtime::{DeliveryAttempt, DeliveryCheckpoint};
    let fixture = Fixture::new("slack").await;
    let store = fixture.store();
    let session = fixture.session().await;
    let pending = PendingDelivery {
        channel: fixture.name(),
        session_id: session.clone(),
        input_message_id: "output-checkpoint".into(),
        target: DeliveryTarget::new("C1", "1.0"),
        after_sequence: 0,
    };
    store
        .save_pending(&pending, "owner-a", LEASE)
        .await
        .unwrap();
    let checkpoint = DeliveryCheckpoint {
        state: json!({"streams":{"out-1":{"handle":"same-handle","sent":6}}}),
        in_flight: Some(DeliveryAttempt {
            key: "reply:out-1:post".into(),
            confirmed: vec!["C1:accepted-part".into()],
            idempotent: false,
            outcome: None,
        }),
        ..Default::default()
    };
    store
        .save_delivery_checkpoint(&session, "output-checkpoint", "owner-a", &checkpoint)
        .await
        .unwrap();
    // A repeated admission cannot replace the owner or discard its output ledger.
    store
        .save_pending(&pending, "owner-b", LEASE)
        .await
        .unwrap();
    assert!(
        store
            .save_delivery_checkpoint(&session, "output-checkpoint", "owner-b", &checkpoint)
            .await
            .is_err()
    );
    store
        .release_pending(&session, "output-checkpoint", "owner-a")
        .await
        .unwrap();
    assert_eq!(
        store.claim_pending("owner-b", LEASE).await.unwrap(),
        [pending]
    );
    let restored = store
        .delivery_checkpoint(&session, "output-checkpoint")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.state, checkpoint.state);
    assert_eq!(restored.in_flight.unwrap().confirmed, ["C1:accepted-part"]);
    assert!(
        store
            .save_delivery_checkpoint(&session, "output-checkpoint", "owner-a", &checkpoint)
            .await
            .is_err()
    );
    assert!(
        store
            .complete_delivery(&session, "output-checkpoint", "owner-a")
            .await
            .is_err()
    );
    assert!(
        store
            .renew_pending(&session, "output-checkpoint", "owner-a", LEASE)
            .await
            .is_err()
    );
    store
        .complete_delivery(&session, "output-checkpoint", "owner-b")
        .await
        .unwrap();
    assert!(
        store
            .delivery_checkpoint(&session, "output-checkpoint")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn sessions_carry_the_channel_tenant_owner_and_origin() {
    let fixture = Fixture::new("ag_ui").await;
    let session_id: SessionId = fixture.session().await.parse().unwrap();
    let row = fixture
        .db
        .get_session(DEFAULT_ORG_ID, session_id)
        .await
        .unwrap()
        .expect("session");
    assert_eq!(row.channel_id, Some(fixture.scope.channel.internal_id));
    assert_eq!(
        row.agent_id.map(|agent| agent.uuid()),
        Some(fixture.scope.context.agent_internal_id)
    );
    assert_eq!(
        row.owner_principal_id,
        fixture.scope.context.owner_principal_id
    );
    assert_eq!(row.source, SessionSource::AgUi.to_string());
    assert_eq!(row.title.as_deref(), Some("Hello"));

    // Rename and discard reach the same session.
    fixture
        .port
        .control(
            &fixture.config(),
            &session_id.to_string(),
            &ControlAction::Rename {
                title: "Renamed".into(),
            },
        )
        .await
        .unwrap();
    let row = fixture
        .db
        .get_session(DEFAULT_ORG_ID, session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.title.as_deref(), Some("Renamed"));
    fixture
        .port
        .discard_session(&fixture.config(), &session_id.to_string())
        .await
        .unwrap();
    assert!(
        fixture
            .db
            .get_session(DEFAULT_ORG_ID, session_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_message_starts_a_turn_and_replays_from_the_cursor() {
    let fixture = Fixture::new("ag_ui").await;
    let session = fixture.session().await;
    let outcome = fixture
        .port
        .send(&fixture.config(), &session, InputMessage::user("hi there"))
        .await
        .unwrap();
    let SendOutcome::Started { input_message_id } = outcome else {
        panic!("expected a started turn, got {outcome:?}")
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.runner.started.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turn started");

    // Replay from the start returns the stored message, carrying its turn.
    let mut events = fixture
        .port
        .events(&fixture.config(), &session, Some(0))
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = events.next().await.expect("event");
            if event.event_type == "input.message" {
                return event;
            }
        }
    })
    .await
    .expect("replayed input message");
    assert!(event.sequence.is_some());
    assert_eq!(event.data["message"]["id"], json!(input_message_id));
}

#[tokio::test]
async fn stable_slack_input_keeps_its_actor_and_server_authored_provenance() {
    let mut fixture = Fixture::new("slack").await;
    let input = everruns_contracts::typed_id::MessageId::new();
    fixture.scope.stable_input_id = Some(input);
    let session = fixture.session().await;
    let actor = everruns_contracts::runtime::channel::ExternalActor {
        actor_id: "U_STABLE".into(),
        actor_name: Some("Stable sender".into()),
        source: "slack".into(),
        metadata: None,
    };
    let message = InputMessage::user("stable Slack input")
        .with_external_actor(actor.clone())
        // Non-email metadata cannot turn this into an email receipt.
        .with_metadata("email_intake_id", json!(Uuid::new_v4()));
    let outcome = fixture
        .port
        .send(&fixture.config(), &session, message.clone())
        .await
        .unwrap();
    let SendOutcome::Started { input_message_id } = outcome else {
        panic!("expected a started turn, got {outcome:?}");
    };
    let canonical: everruns_contracts::typed_id::MessageId = input_message_id.parse().unwrap();
    let client_id = input.uuid().to_string();
    let stored = fixture
        .db
        .find_input_message_by_client_id(session.parse().unwrap(), &client_id)
        .await
        .unwrap()
        .expect("the stable client input");
    assert_eq!(stored.data["message"]["id"], json!(canonical));
    assert_eq!(
        stored.data["message"]["metadata"][everruns_core::message::CLIENT_MESSAGE_ID_METADATA_KEY],
        json!(client_id)
    );
    assert_eq!(stored.data["message"]["external_actor"], json!(actor));
    let participant = stored.metadata.as_ref().unwrap()["participant_id"]
        .as_str()
        .expect("the channel participant is recorded");
    let participant_id: everruns_contracts::typed_id::SessionParticipantId =
        participant.parse().unwrap();
    let participants = fixture
        .db
        .list_session_participants(DEFAULT_ORG_ID, session.parse().unwrap())
        .await
        .unwrap();
    assert!(participants.iter().any(|row| {
        row.id == participant_id
            && row.kind == "user"
            && row.principal_id == fixture.scope.context.owner_principal_id
    }));
    let mut expected = crate::execution_metadata::channel_message_metadata(
        fixture.scope.context.public_id,
        fixture.scope.context.owner_principal_id,
        fixture.scope.context.actor_id,
    );
    expected["participant_id"] = json!(participant);
    expected["agent_id"] = json!(fixture.scope.context.agent_id);
    assert_eq!(stored.metadata, Some(expected));
    let retry = fixture
        .port
        .send(&fixture.config(), &session, message)
        .await
        .unwrap();
    assert_eq!(
        retry,
        SendOutcome::Started { input_message_id },
        "a retry must return the same canonical input"
    );
    let messages = fixture
        .db
        .list_message_events_limited(session.parse().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|event| event.event_type == "input.message")
            .count(),
        1,
        "a retry must not store a second input"
    );
}

#[tokio::test]
async fn the_host_binds_one_session_per_conversation_on_postgres() {
    let fixture = Fixture::new("ag_ui").await;
    let host = ChannelHost::builder(Arc::new(fixture.port.clone()))
        .store(Arc::new(fixture.store()))
        .build();
    let channel = ResolvedChannel::streaming(fixture.config(), "ag_ui");

    let first = host
        .conversation(&channel, "thread-9", "First")
        .await
        .unwrap();
    assert!(first.created);
    let again = host
        .conversation(&channel, "thread-9", "First")
        .await
        .unwrap();
    assert_eq!(again.session_id, first.session_id);
    assert!(!again.created);

    let turn = host
        .stream_turn(&channel, &first.session_id, InputMessage::user("hello"))
        .await
        .unwrap();
    assert!(matches!(turn.outcome, SendOutcome::Started { .. }));
}

#[tokio::test]
async fn names_that_are_no_live_row_resolve_to_nothing() {
    let fixture = Fixture::new("slack").await;
    let resolver = ServerChannelResolver::new(fixture.db.clone(), None);
    assert!(resolver.resolve("slack").await.unwrap().is_none());
    assert!(
        resolver
            .resolve(&Uuid::now_v7().to_string())
            .await
            .unwrap()
            .is_none()
    );
    // Not on the host yet: each channel type joins in its own change.
    assert!(resolver.resolve(&fixture.name()).await.unwrap().is_none());
}

#[tokio::test]
async fn existing_shared_webhook_sessions_keep_their_conversation() {
    let fixture = Fixture::new("webhook").await;
    let ServerChannelScope {
        context, channel, ..
    } = &fixture.scope;
    let create = |tags: Vec<String>| {
        let sessions = SessionService::new(fixture.db.clone());
        async move {
            sessions
                .create_from_channel(
                    &everruns_core::Caller::internal(DEFAULT_ORG_ID),
                    context.harness_id.uuid(),
                    Some(context.agent_internal_id),
                    context.agent_id,
                    Some(channel.internal_id),
                    None,
                    context.owner_principal_id,
                    None,
                    SessionSource::Webhook,
                    crate::domains::sessions::types::CreateSessionRequest {
                        tags,
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
                .id
        }
    };
    // What the tag lookup created before the host: the shared session, and
    // per-invocation ones that must not be picked.
    let tags = vec![
        format!("app:{}", context.public_id),
        format!("app_channel:{}", channel.public_id),
        "app_channel_type:webhook".to_string(),
        "__internal:app_invocation".to_string(),
    ];
    let mut per_invocation = tags.clone();
    per_invocation.push(format!("app_invocation:{}", Uuid::now_v7()));
    create(per_invocation).await;
    let shared = create(tags.clone()).await;
    create(tags).await;

    crate::storage::test_database::apply_historical_channel_bindings(
        fixture.db.database().pool(),
        include_str!("../../../migrations/legacy/211_webhook_channel_bindings.sql"),
    )
    .await;

    assert_eq!(
        fixture
            .store()
            .session_for(&fixture.name(), "webhook:shared")
            .await
            .unwrap(),
        Some(shared.to_string())
    );
}

#[tokio::test]
async fn thread_channels_resolve_as_streaming_channels() {
    for (channel_type, kind) in [("ag_ui", "ag_ui"), ("fcp", "fcp"), ("a2a", "a2a")] {
        let fixture = Fixture::with_config(
            channel_type,
            json!({ "api_key_hash": "hash", "api_key_prefix": "evra2a_", "message": "{{a2a.text}}" }),
        )
        .await;
        let resolver = ServerChannelResolver::new(fixture.db.clone(), None);
        let channel = resolver
            .resolve(&fixture.name())
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{channel_type} resolves"));
        assert!(channel.driver().is_none());
        assert_eq!(channel.platform(), kind);
    }
}

#[tokio::test]
async fn an_identified_caller_owns_the_sessions_it_starts() {
    let fixture = Fixture::new("ag_ui").await;
    let principals = crate::domains::users::PrincipalService::new(fixture.db.clone());
    let parent = principals
        .ensure_org_principal(DEFAULT_ORG_ID)
        .await
        .unwrap();
    let visitor = fixture
        .db
        .resolve_runtime_identity(crate::storage::runtime_identity::VerifiedRuntimeIdentity {
            org_id: DEFAULT_ORG_ID,
            provider: "anonymous".into(),
            realm: fixture.name(),
            subject: "visitor-1".into(),
            name: "User".into(),
            avatar_url: None,
            management_user_id: None,
        })
        .await
        .unwrap();
    let caller = principals
        .ensure_actor_principal(DEFAULT_ORG_ID, visitor.id, parent.id)
        .await
        .unwrap()
        .id;
    let mut scope = fixture.scope.clone();
    scope.runtime_owner = Some(caller);
    let session = fixture
        .port
        .create_session(NewChannelSession {
            channel: ChannelConfig {
                scope: ChannelScope::new(scope),
                ..ChannelConfig::new(fixture.name())
            },
            binding_key: Some("thread:t|virtual_user:v".into()),
            title: "Caller thread".into(),
            metadata: json!({}),
        })
        .await
        .unwrap();
    let row = fixture
        .db
        .get_session(DEFAULT_ORG_ID, session.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.owner_principal_id, caller);
    assert_eq!(row.resolved_owner_user_id, None);
}

/// Sessions the tag lookups created before the host, as each surface tagged
/// them.
async fn tagged_session(fixture: &Fixture, tags: &[String]) -> SessionId {
    let ServerChannelScope {
        context, channel, ..
    } = &fixture.scope;
    SessionService::new(fixture.db.clone())
        .create_from_channel(
            &everruns_core::Caller::internal(DEFAULT_ORG_ID),
            context.harness_id.uuid(),
            Some(context.agent_internal_id),
            context.agent_id,
            Some(channel.internal_id),
            None,
            context.owner_principal_id,
            None,
            SessionSource::AgUi,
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
async fn existing_threads_keep_their_conversation() {
    let ag_ui = Fixture::new("ag_ui").await;
    let app = format!("ag_ui:app:{}", ag_ui.scope.context.public_id);
    let anonymous = tagged_session(&ag_ui, &[app.clone(), "ag_ui:thread:t1".into()]).await;
    tagged_session(&ag_ui, &[app.clone(), "ag_ui:thread:t1".into()]).await;
    let identified = tagged_session(
        &ag_ui,
        &[
            app,
            "ag_ui:thread:t1".into(),
            "ag_ui:virtual_user:vu_1".into(),
        ],
    )
    .await;

    let fcp = Fixture::new("fcp").await;
    let fcp_session = tagged_session(
        &fcp,
        &[
            format!("fcp:app:{}", fcp.scope.context.public_id),
            format!("fcp:endpoint:{}", fcp.scope.channel.public_id),
        ],
    )
    .await;

    for fixture in [&ag_ui, &fcp] {
        crate::storage::test_database::apply_historical_channel_bindings(
            fixture.db.database().pool(),
            include_str!("../../../migrations/legacy/212_thread_channel_bindings.sql"),
        )
        .await;
    }

    let bound = |fixture: &Fixture, key: String| {
        let store = fixture.store();
        let name = fixture.name();
        async move { store.session_for(&name, &key).await.unwrap() }
    };
    assert_eq!(
        bound(&ag_ui, "thread:t1".into()).await,
        Some(anonymous.to_string())
    );
    assert_eq!(
        bound(&ag_ui, "thread:t1|virtual_user:vu_1".into()).await,
        Some(identified.to_string())
    );
    // Cookies set before the host carry the bare session uuid.
    assert_eq!(
        bound(&fcp, fcp_session.uuid().to_string()).await,
        Some(fcp_session.to_string())
    );
}

#[tokio::test]
async fn an_existing_shared_a2a_session_keeps_its_conversation() {
    let fixture = Fixture::new("a2a").await;
    let ServerChannelScope {
        context, channel, ..
    } = &fixture.scope;
    let tags = vec![
        format!("app:{}", context.public_id),
        format!("app_channel:{}", channel.public_id),
        "app_channel_type:a2a".to_string(),
        "__internal:app_invocation".to_string(),
    ];
    // Frozen backfills need the original tags, before the retirement migration.
    // Per-invocation and per-caller sessions carried an `app_invocation:` tag.
    let mut per_caller = tags.clone();
    per_caller.push(format!("app_invocation:{}", Uuid::now_v7()));
    per_caller.push("pact:user:someone".to_string());
    tagged_session(&fixture, &per_caller).await;
    let shared = tagged_session(&fixture, &tags).await;

    crate::storage::test_database::apply_historical_channel_bindings(
        fixture.db.database().pool(),
        include_str!("../../../migrations/legacy/213_a2a_channel_bindings.sql"),
    )
    .await;

    assert_eq!(
        fixture
            .store()
            .session_for(&fixture.name(), "a2a:shared")
            .await
            .unwrap(),
        Some(shared.to_string())
    );
}

#[tokio::test]
async fn scheduled_channel_delivery_follows_transaction_commit_or_rollback() {
    use crate::storage::transaction;

    let fixture = Fixture::new("ag_ui").await;
    let store = fixture.store();
    let session = fixture.session().await;
    let pending = PendingDelivery {
        channel: fixture.name(),
        session_id: session,
        input_message_id: "scheduled_input".into(),
        target: DeliveryTarget::new("C1", "thread"),
        after_sequence: 0,
    };

    let (rolled_back, receiver) = tokio::sync::oneshot::channel();
    let result: anyhow::Result<()> = transaction::scope(
        &fixture.db,
        async {
            store.save_pending(&pending, "owner", LEASE).await?;
            store.spawn_delivery(Box::pin(async move {
                let _ = rolled_back.send(());
            }));
            anyhow::bail!("injected receipt failure");
        },
        anyhow::Error::from,
    )
    .await;
    assert!(result.is_err());
    assert!(
        receiver.await.is_err(),
        "rollback must discard delivery work"
    );
    assert!(
        store
            .claim_pending("recovery", LEASE)
            .await
            .unwrap()
            .is_empty()
    );

    let (committed, mut receiver) = tokio::sync::oneshot::channel();
    let committed_store = fixture.store();
    let committed_pending = pending.clone();
    let result: anyhow::Result<()> = transaction::scope(
        &fixture.db,
        async {
            store.save_pending(&pending, "owner", LEASE).await?;
            store.spawn_delivery(Box::pin(async move {
                // A different task sees the recovery row only after commit.
                committed_store
                    .release_pending(
                        &committed_pending.session_id,
                        &committed_pending.input_message_id,
                        "owner",
                    )
                    .await
                    .unwrap();
                let rows = committed_store
                    .claim_pending("recovery", LEASE)
                    .await
                    .unwrap();
                let _ = committed.send(rows);
            }));
            tokio::task::yield_now().await;
            assert!(
                matches!(
                    receiver.try_recv(),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                ),
                "delivery must not run inside the transaction"
            );
            Ok(())
        },
        anyhow::Error::from,
    )
    .await;
    result.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), receiver)
            .await
            .unwrap()
            .unwrap(),
        vec![pending],
    );
}

/// What the stub data plane was asked: (session, command, body).
type DpCommands = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

/// A data plane that takes session commands and streams a short turn.
async fn stub_data_plane() -> (String, DpCommands) {
    use axum::extract::{Path, State};
    let seen = DpCommands::default();
    async fn command(
        State(seen): State<DpCommands>,
        Path((_org, session, command)): Path<(String, String, String)>,
        axum::Json(body): axum::Json<serde_json::Value>,
    ) -> axum::Json<serde_json::Value> {
        seen.lock().unwrap().push((session, command, body.clone()));
        axum::Json(json!({ "id": body["id"], "status": "accepted", "disposition": "started" }))
    }
    async fn sse(
        axum::extract::RawQuery(raw): axum::extract::RawQuery,
    ) -> axum::response::Response {
        // From the start: the turn's events, then the connection cycles. A
        // reconnect after them finds nothing new.
        let body = if raw
            .as_deref()
            .unwrap_or_default()
            .contains("after_sequence=3")
        {
            "event: connected\ndata: {\"sequence\":3}\n\nevent: disconnecting\ndata: {}\n\n"
                .to_owned()
        } else {
            let event = |seq: i32, kind: &str, data: serde_json::Value| {
                let envelope = json!({
                    "type": kind,
                    "sequence": seq,
                    "context": { "input_message_id": "message_1", "turn_id": "turn_1" },
                    "data": data,
                });
                format!("event: {kind}\nid: event_{seq}\ndata: {envelope}\n\n")
            };
            [
                "event: connected\ndata: {\"sequence\":0}\n\n".to_owned(),
                event(1, "input.message", json!({ "message": { "id": "message_1" } })),
                event(2, "output.message.completed", json!({ "message": { "content": [{ "type": "text", "text": "Hello from the shard." }] } })),
                event(3, "turn.completed", json!({ "turn_id": "turn_1" })),
                "event: disconnecting\ndata: {}\n\n".to_owned(),
            ]
            .concat()
        };
        axum::response::Response::builder()
            .header("content-type", "text/event-stream")
            .body(axum::body::Body::from(body))
            .unwrap()
    }
    let app = axum::Router::new()
        .route(
            "/v1/namespaces/{org}/sessions/{session}/sse",
            axum::routing::get(sse),
        )
        .route(
            "/v1/namespaces/{org}/sessions/{session}/commands/{command}",
            axum::routing::post(command),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, seen)
}

/// A channel's session on a v2 data plane (step 11.5): its messages (with
/// the thread's metadata and the sender), cancel and prior conversation go
/// to the data plane, never to the platform's workers, and its events come
/// from the data plane's stream, followed across a cycled connection.
#[tokio::test]
async fn a_v2_channel_session_runs_on_its_data_plane() {
    use crate::domains::data_plane::{ControlPlane, Link, enable_org};
    // Org 2 is the data plane tests' org: no test keeps it on v1.
    const ORG: i64 = 2;
    let mut fixture = Fixture::in_org("slack", json!({}), ORG).await;
    let input = everruns_contracts::typed_id::MessageId::new();
    fixture.scope.stable_input_id = Some(input);
    let session = fixture.session().await;
    let (url, seen) = stub_data_plane().await;
    let encryption = Arc::new(
        crate::storage::EncryptionService::new(
            "kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            &[],
        )
        .unwrap(),
    );
    let cp = ControlPlane::new(
        fixture.db.clone(),
        Some(encryption),
        Link {
            token: None,
            dp_key: Some(everruns_contracts::dataplane_seal::random_key()),
        },
    );
    cp.db
        .dp_upsert_data_plane("dp-1", &url, &url)
        .await
        .unwrap();
    enable_org(&cp, ORG, "dp-1").await.unwrap();
    let now = chrono::Utc::now();
    cp.db
        .dp_upsert_session_summary(crate::storage::DpSessionSummary {
            session_id: &session,
            org_id: ORG,
            data_plane_id: "dp-1",
            agent_id: "ak_x",
            session_version: 0,
            title: "",
            status: "started",
            turns: 0,
            cost_micros: 0,
            created_at: now,
            last_activity_at: now,
        })
        .await
        .unwrap();

    let actor = everruns_contracts::runtime::channel::ExternalActor {
        actor_id: "U1".into(),
        actor_name: Some("Ann".into()),
        source: "slack".into(),
        metadata: None,
    };
    let message = InputMessage::user("what's new?")
        .with_metadata("slack_thread_ts", json!("1700000000.0001"))
        .with_external_actor(actor.clone());
    let outcome = fixture
        .port
        .send(&fixture.config(), &session, message)
        .await
        .unwrap();
    assert!(
        matches!(&outcome, SendOutcome::Started { input_message_id } if input_message_id == &input.to_string()),
        "{outcome:?}"
    );
    assert!(
        fixture.runner.started.lock().unwrap().is_empty(),
        "no worker ran it"
    );
    fixture
        .port
        .control(&fixture.config(), &session, &ControlAction::Cancel)
        .await
        .unwrap();
    fixture
        .port
        .seed(
            &fixture.config(),
            &session,
            vec![InputMessage::user("earlier in the thread")],
        )
        .await
        .unwrap();
    {
        let seen = seen.lock().unwrap();
        let commands: Vec<&str> = seen.iter().map(|(_, c, _)| c.as_str()).collect();
        assert_eq!(commands, ["messages", "cancel-turn", "seed"]);
        let (to, _, body) = &seen[0];
        assert_eq!(to, &session);
        assert_eq!(
            body["id"],
            json!(input),
            "the durable input identity survives"
        );
        assert_eq!(body["parts"][0]["text"], "what's new?");
        assert_eq!(body["metadata"]["slack_thread_ts"], "1700000000.0001");
        assert_eq!(body["external_actor"], json!(actor), "{body}");
        assert_eq!(
            seen[2].2["messages"][0]["content"][0]["text"],
            "earlier in the thread"
        );
    }

    // Whose turn it is counts only for an agent with something of the
    // person's own: naming them for every agent would take away its service
    // logins (`personal::person_bound`).
    let ann = fixture
        .db
        .resolve_runtime_identity(crate::storage::runtime_identity::VerifiedRuntimeIdentity {
            org_id: ORG,
            provider: "slack".into(),
            realm: "T1".into(),
            subject: "U1".into(),
            name: "Ann".into(),
            avatar_url: None,
            management_user_id: None,
        })
        .await
        .unwrap()
        .id;
    fixture.scope.runtime_subject =
        crate::domains::agent_channels::api_sessions::end_user_principal(
            &fixture.db,
            ORG,
            ann,
            "active",
        )
        .await
        .unwrap()
        .map(|person| person.principal_id);
    let agent = fixture.scope.context.agent_internal_id;
    for (capabilities, expected) in [
        (vec![], None),
        (vec![("user_mcp".to_string(), 0, json!({}))], Some(ann)),
    ] {
        fixture
            .db
            .set_agent_capabilities(agent, capabilities)
            .await
            .unwrap();
        let input = everruns_contracts::typed_id::MessageId::new();
        fixture.scope.stable_input_id = Some(input);
        fixture
            .port
            .send(&fixture.config(), &session, InputMessage::user("hi"))
            .await
            .unwrap();
        let recorded: Option<Option<everruns_contracts::typed_id::ActorId>> = sqlx::query_scalar(
            "SELECT actor_id FROM runtime_invocations WHERE input_message_id = $1",
        )
        .bind(input.uuid())
        .fetch_optional(fixture.db.pool())
        .await
        .unwrap();
        assert_eq!(recorded.flatten(), expected);
    }

    let mut events = fixture
        .port
        .events(&fixture.config(), &session, None)
        .await
        .unwrap();
    let mut kinds = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while kinds.len() < 3 {
            let event = events.next().await.expect("an event");
            kinds.push(event.event_type.clone());
            if event.event_type == "output.message.completed" {
                assert_eq!(event.input_message_id.as_deref(), Some("message_1"));
            }
        }
    })
    .await
    .expect("the turn's events");
    assert_eq!(
        kinds,
        [
            "input.message",
            "output.message.completed",
            "turn.completed"
        ]
    );
}

/// Production 2026-12-01: one turn wrote 400 MB of `llm.generation` rows and
/// every server recovering its Slack delivery replayed the whole session into
/// memory. Delivery replay starts at its turn and reads only the event types
/// delivery uses, page by page.
#[tokio::test]
async fn delivery_replay_starts_at_its_turn_and_skips_diagnostic_events() {
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::channel_runtime::{ChannelEventStream, DELIVERY_EVENT_TYPES};
    use everruns_core::events::{EventContext, EventRequest, LlmGenerationData, TurnStartedData};

    let fixture = Fixture::new("slack").await;
    let session = fixture.session().await;
    let session_id: SessionId = session.parse().unwrap();
    let config = fixture.config();
    let events = crate::services::EventService::new(fixture.db.clone(), EventDelivery::in_memory());
    let generation = |context: EventContext| {
        let mut data = LlmGenerationData::success(
            vec![],
            vec![],
            None,
            vec![],
            "model".into(),
            None,
            None,
            None,
            None,
        );
        data.request_body = Some(json!("x".repeat(64 * 1024)));
        EventRequest::new(session_id, context, data)
    };
    // An earlier turn's diagnostics, before this turn's message.
    events
        .emit_batch_returning_last((0..3).map(|_| generation(EventContext::empty())).collect())
        .await
        .unwrap();
    let SendOutcome::Started { input_message_id } = fixture
        .port
        .send(&config, &session, InputMessage::user("hi there"))
        .await
        .unwrap()
    else {
        panic!("expected a started turn")
    };
    let input: MessageId = input_message_id.parse().unwrap();
    let turn = TurnId::new();
    let context = EventContext::turn(turn, input);
    // More turn starts than one replay page, between this turn's diagnostics.
    let mut batch: Vec<EventRequest> = Vec::new();
    for _ in 0..(port::REPLAY_PAGE + 10) {
        batch.push(generation(context.clone()));
        batch.push(EventRequest::new(
            session_id,
            context.clone(),
            TurnStartedData {
                turn_id: turn,
                input_message_id: input,
                input_content: None,
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        ));
    }
    events.emit_batch_returning_last(batch).await.unwrap();

    async fn replayed(mut stream: ChannelEventStream) -> Vec<(String, Option<i64>)> {
        let mut seen = Vec::new();
        while let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_millis(500), stream.next()).await
        {
            seen.push((event.event_type, event.sequence));
        }
        seen
    }
    let everything = replayed(
        fixture
            .port
            .events(&config, &session, Some(0))
            .await
            .unwrap(),
    )
    .await;
    let input_sequence = everything
        .iter()
        .find(|(event_type, _)| event_type == "input.message")
        .and_then(|(_, sequence)| *sequence)
        .expect("input message stored");
    assert!(input_sequence > 3, "earlier diagnostics come first");
    assert!(everything.iter().any(|(t, _)| t == "llm.generation"));

    let resume = fixture
        .port
        .turn_resume_after(&config, &session, &input_message_id)
        .await
        .unwrap();
    assert_eq!(resume, Some(input_sequence - 1));
    assert_eq!(
        fixture
            .port
            .turn_resume_after(&config, &session, &MessageId::new().to_string())
            .await
            .unwrap(),
        None
    );

    let delivery = replayed(
        fixture
            .port
            .delivery_events(&config, &session, resume)
            .await
            .unwrap(),
    )
    .await;
    assert!(
        delivery
            .iter()
            .all(|(t, _)| DELIVERY_EVENT_TYPES.contains(&t.as_str())),
        "delivery replay read {delivery:?}"
    );
    let starts = delivery.iter().filter(|(t, _)| t == "turn.started").count();
    assert_eq!(
        starts,
        (port::REPLAY_PAGE + 10) as usize,
        "every page replayed"
    );
    let sequences: Vec<_> = delivery.iter().filter_map(|(_, s)| *s).collect();
    assert!(sequences.windows(2).all(|pair| pair[0] < pair[1]));
}

#[tokio::test]
async fn recovery_abandons_a_delivery_claimed_too_often_or_too_late() {
    use crate::storage::repositories::{MAX_RECOVERY_AGE, MAX_RECOVERY_ATTEMPTS};
    let fixture = Fixture::new("slack").await;
    let store = fixture.store();
    let session = fixture.session().await;
    let pending = |id: &str| PendingDelivery {
        channel: fixture.name(),
        session_id: session.clone(),
        input_message_id: id.into(),
        target: DeliveryTarget::new("C1", "1.0"),
        after_sequence: 0,
    };
    let abandoned = |id: &'static str| {
        let db = fixture.db.clone();
        let session: Uuid = session.parse::<SessionId>().unwrap().uuid();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT abandoned_at IS NOT NULL FROM channel_pending_deliveries WHERE session_id=$1 AND input_message_id=$2",
            )
            .bind(session)
            .bind(id)
            .fetch_one(db.database().pool())
            .await
            .expect("the row is kept")
        }
    };

    // Every claim of a delivery that dies with its process counts.
    store
        .save_pending(&pending("crashes"), "a", Duration::ZERO)
        .await
        .unwrap();
    for attempt in 0..MAX_RECOVERY_ATTEMPTS {
        let claimed = store.claim_pending("b", LEASE).await.unwrap();
        assert_eq!(claimed.len(), 1, "attempt {attempt}");
        // A release for an unavailable channel gives its attempt back.
        store
            .release_pending(&session, "crashes", "b")
            .await
            .unwrap();
        assert_eq!(store.claim_pending("b", LEASE).await.unwrap().len(), 1);
        store
            .renew_pending(&session, "crashes", "b", Duration::ZERO)
            .await
            .unwrap();
    }
    assert!(store.claim_pending("c", LEASE).await.unwrap().is_empty());
    assert!(abandoned("crashes").await);

    // A reply owed for longer than a day is not recovered either.
    store
        .save_pending(&pending("late"), "a", Duration::ZERO)
        .await
        .unwrap();
    sqlx::query("UPDATE channel_pending_deliveries SET created_at = NOW() - make_interval(secs => $1) WHERE input_message_id = 'late'")
        .bind(MAX_RECOVERY_AGE.as_secs_f64() + 60.0)
        .execute(fixture.db.database().pool())
        .await
        .unwrap();
    assert!(store.claim_pending("c", LEASE).await.unwrap().is_empty());
    assert!(abandoned("late").await);
}
