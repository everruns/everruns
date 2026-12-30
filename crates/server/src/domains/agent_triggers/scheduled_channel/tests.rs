//! Real PostgreSQL, the real immutable sealer and channel host; shard admission
//! and provider writes are controlled at their external boundaries.
use super::*;
use async_trait::async_trait;
use everruns_contracts::runtime::channel::{
    ChannelDeliveryAdapter, ChannelError, DeliveryContext, DeliveryResult, OutboundChannelMessage,
};
use everruns_contracts::typed_id::SessionId;
use everruns_core::channel::SessionBinding;
use everruns_core::channel_runtime::{
    ChannelConfig, ChannelEventStream, ChannelHost, ChannelSessionPort, DeliveryEvent,
    NewChannelSession,
};
use everruns_core::host::{TurnBackend, TurnRequest, TurnTicket};
use everruns_core::{Caller, DEFAULT_ORG_ID};
use everruns_durable::{PostgresWorkflowEventStore, TaskDefinition, TaskQueue};
use futures::StreamExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::channels::host::ServerChannelResolver;
use crate::channels::slack::host_tests::{Slack, slack_config};
use crate::domains::agent_triggers::{CreateAgentTrigger, invoke_scheduled_agent_trigger};
use crate::domains::common::{Command, Ctx};
use crate::domains::messages::{MessageService, trusted_provenance};
use crate::domains::sessions::SessionService;
use crate::live_updates::event_delivery::EventDelivery;

struct UnusedRunner;
#[async_trait]
impl TurnBackend for UnusedRunner {
    async fn start_turn(&self, _: TurnRequest) -> everruns_contracts::error::Result<TurnTicket> {
        panic!("v2 admission must not use the v1 runner")
    }
    async fn cancel(&self, _: SessionId) -> everruns_contracts::error::Result<bool> {
        Ok(false)
    }
    async fn is_running(&self, _: SessionId) -> bool {
        false
    }
    async fn active_count(&self) -> usize {
        0
    }
}

struct Port {
    db: Arc<StorageBackend>,
    encryption: EncryptionService,
    admitted: Mutex<HashMap<MessageId, Value>>,
    stamps: Mutex<Vec<Value>>,
    texts: Mutex<Vec<String>>,
    lose_reply: AtomicBool,
    attempts: AtomicUsize,
}
#[async_trait]
impl ChannelSessionPort for Port {
    async fn create_session(&self, request: NewChannelSession) -> Result<String, ChannelError> {
        assert!(
            !crate::storage::transaction::in_transaction(),
            "fresh CP session must commit independently before its input proof"
        );
        let scope = request.channel.scope.get::<ServerChannelScope>().unwrap();
        let mut row = crate::storage::test_database::test_session_row(scope.context.org_id);
        row.channel_id = Some(scope.channel.internal_id);
        row.agent_id = Some(scope.context.agent_internal_id.into());
        Ok(self.db.create_session(row).await?.id.to_string())
    }
    async fn discard_session(
        &self,
        channel: &ChannelConfig,
        session: &str,
    ) -> Result<(), ChannelError> {
        let scope = channel.scope.get::<ServerChannelScope>().unwrap();
        self.db
            .delete_session(scope.context.org_id, session.parse().unwrap())
            .await?;
        Ok(())
    }
    async fn send(
        &self,
        channel: &ChannelConfig,
        session: &str,
        message: InputMessage,
    ) -> Result<SendOutcome, ChannelError> {
        assert!(
            !crate::storage::transaction::in_transaction(),
            "write-ahead proof must not borrow a task transaction connection"
        );
        let scope = channel.scope.get::<ServerChannelScope>().unwrap();
        let id = scope.stable_input_id.expect("trusted durable identity");
        let parts = serde_json::to_value(&message.content).unwrap();
        let metadata = serde_json::to_value(&message.metadata).unwrap();
        let actor = serde_json::to_value(&message.external_actor).unwrap();
        let provenance = crate::execution_metadata::channel_message_metadata(
            scope.context.public_id,
            scope.context.owner_principal_id,
            scope.context.actor_id,
        );
        let stamp = trusted_provenance::seal(
            self.db.as_ref(),
            &self.encryption,
            trusted_provenance::Input {
                org: scope.context.org_id,
                session: session.parse().unwrap(),
                message: id,
                parts: &parts,
                metadata: &metadata,
                actor: &actor,
            },
            &provenance,
        )
        .await?;
        self.stamps.lock().unwrap().push(stamp);
        self.texts
            .lock()
            .unwrap()
            .push(message.content[0].as_text().unwrap().to_owned());
        self.attempts.fetch_add(1, Ordering::SeqCst);
        let intent = json!({"parts":parts,"metadata":metadata,"actor":actor});
        {
            let mut admitted = self.admitted.lock().unwrap();
            if let Some(old) = admitted.get(&id) {
                assert_eq!(old, &intent, "retry changed frozen business input");
            } else {
                admitted.insert(id, intent);
            }
        }
        if self.lose_reply.swap(false, Ordering::SeqCst) {
            return Err(ChannelError::Other(anyhow::anyhow!(
                "injected lost admission reply"
            )));
        }
        Ok(SendOutcome::Pending {
            input_message_id: id.to_string(),
        })
    }
    async fn events(
        &self,
        channel: &ChannelConfig,
        _: &str,
        _: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError> {
        let id = channel
            .scope
            .get::<ServerChannelScope>()
            .unwrap()
            .stable_input_id
            .unwrap()
            .to_string();
        let event = |n, kind: &str, data| DeliveryEvent {
            sequence: Some(n),
            event_type: kind.into(),
            data,
            input_message_id: Some(id.clone()),
            turn_id: Some("scheduled-turn".into()),
            turn_traceparent: None,
        };
        Ok(futures::stream::iter([
            event(1,"turn.started",json!({})),
            event(2,"output.message.completed",json!({"message":{"id":"reply","content":[{"type":"text","text":"Prepared reply"}]}})),
            event(3,"turn.completed",json!({})),
        ]).boxed())
    }
}

struct Provider {
    db: Arc<StorageBackend>,
    task: Uuid,
    posts: AtomicUsize,
}
#[async_trait]
impl ChannelDeliveryAdapter for Provider {
    fn platform(&self) -> &str {
        "slack"
    }
    async fn deliver(&self, _: &OutboundChannelMessage, _: &DeliveryContext) -> DeliveryResult {
        let (complete, audits): (bool, i64) = sqlx::query_as("SELECT result ? 'session_id', (SELECT count(*) FROM agent_trigger_deliveries d WHERE d.trigger_id=r.trigger_id AND d.status='dispatched') FROM scheduled_trigger_invocations r WHERE task_id=$1")
            .bind(self.task).fetch_one(self.db.pool()).await.unwrap();
        assert!(
            complete && audits == 1,
            "provider work precedes committed receipt/audit"
        );
        self.posts.fetch_add(1, Ordering::SeqCst);
        DeliveryResult::Ok
    }
    async fn send_ack(&self, _: &str, _: &str, _: &DeliveryContext) -> DeliveryResult {
        DeliveryResult::Ok
    }
}

struct Fixture {
    slack: Slack,
    channels: ServerChannels,
    sessions: SessionService,
    messages: MessageService,
    trigger: everruns_contracts::typed_id::TriggerId,
    agent: String,
    task: Uuid,
    port: Arc<Port>,
    provider: Arc<Provider>,
}
impl Fixture {
    async fn new() -> Self {
        let slack = Slack::new(slack_config(SessionBinding::Requester)).await;
        let db = slack.db.clone();
        let store = Arc::new(PostgresWorkflowEventStore::new(
            db.database().pool().clone(),
        ));
        let ctx = Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID), db.clone(), None)
            .with_workflow_store(Some(store.clone()));
        let agent = db
            .get_agent(DEFAULT_ORG_ID, slack.context.agent_id.unwrap())
            .await
            .unwrap()
            .unwrap()
            .public_id;
        let command: CreateAgentTrigger = serde_json::from_value(json!({"agent_id":agent,"trigger_type":"schedule","cron_expression":"0 7 * * *","message":"First {{invocation.triggered_at}}","session_mode":"shared_session","target_channel_id":slack.channel.public_id,"target_binding_key":"slack:user:U1"})).unwrap();
        let trigger = command.execute(&ctx).await.unwrap().id;
        let task = store
            .enqueue_task(TaskDefinition {
                workflow_id: None,
                activity_id: "prepared-channel".into(),
                activity_type: "invoke_agent_trigger".into(),
                input: json!({"org_id":DEFAULT_ORG_ID,"agent_id":agent,"trigger_id":trigger}),
                options: Default::default(),
            })
            .await
            .unwrap();
        db.dp_upsert_data_plane("prepared-dp", "http://127.0.0.1:1", "http://127.0.0.1:1")
            .await
            .unwrap();
        db.dp_insert_org(DEFAULT_ORG_ID, "prepared-dp", "fixture-key", &[0])
            .await
            .unwrap();
        let provider = Arc::new(Provider {
            db: db.clone(),
            task,
            posts: AtomicUsize::new(0),
        });
        let mut state = slack.state.clone();
        state.delivery_adapter = provider.clone();
        let resolver = ServerChannelResolver::new(db.clone(), None).with_slack(state);
        let port = Arc::new(Port {
            db: db.clone(),
            encryption: EncryptionService::new(
                "kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                &[],
            )
            .unwrap(),
            admitted: Mutex::new(HashMap::new()),
            stamps: Mutex::new(Vec::new()),
            texts: Mutex::new(Vec::new()),
            lose_reply: AtomicBool::new(false),
            attempts: AtomicUsize::new(0),
        });
        let channels = ServerChannels {
            host: ChannelHost::builder(port.clone())
                .store(Arc::new(PgChannelStore::new(db.clone())))
                .resolver(Arc::new(resolver.clone()))
                .build(),
            resolver,
        };
        let sessions = SessionService::new(db.clone());
        let messages = MessageService::new(db, Arc::new(UnusedRunner), EventDelivery::in_memory());
        Self {
            slack,
            channels,
            sessions,
            messages,
            trigger,
            agent,
            task,
            port,
            provider,
        }
    }
    async fn invoke(&self) -> Result<AgentTriggerInvocationResult, CommandError> {
        tokio::time::timeout(
            Duration::from_secs(10),
            invoke_scheduled_agent_trigger(
                &self.slack.db,
                &self.sessions,
                &self.messages,
                Some(&self.channels),
                None,
                DEFAULT_ORG_ID,
                &self.agent,
                &self.trigger.to_string(),
                self.task,
            ),
        )
        .await
        .expect("scheduled channel waited for its own transaction connection")
    }
    async fn prepared(&self) -> Prepared {
        decode(
            self.slack
                .db
                .scheduled_channel_preparation(self.task, DEFAULT_ORG_ID, self.trigger)
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap()
    }
    async fn settled(&self) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let count: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM channel_pending_deliveries")
                        .fetch_one(self.slack.db.pool())
                        .await
                        .unwrap();
                if self.provider.posts.load(Ordering::SeqCst) == 1 && count == 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("one completed prepared channel reply");
    }
}

#[tokio::test]
async fn fresh_conversation_lost_reply_reuses_committed_intent_with_one_pool_connection() {
    let fixture = Fixture::new().await;
    let mut held = Vec::new();
    for _ in 1..fixture.slack.db.pool().options().get_max_connections() {
        held.push(fixture.slack.db.pool().acquire().await.unwrap());
    }
    fixture.port.lose_reply.store(true, Ordering::SeqCst);
    assert!(fixture.invoke().await.is_err());
    let prepared = fixture.prepared().await;
    assert!(prepared.result.is_some());
    assert!(
        fixture
            .slack
            .db
            .scheduled_trigger_invocation(fixture.task, DEFAULT_ORG_ID, fixture.trigger)
            .await
            .unwrap()
            .is_none()
    );
    let raw: Value =
        sqlx::query_scalar("SELECT result FROM scheduled_trigger_invocations WHERE task_id=$1")
            .bind(fixture.task)
            .fetch_one(fixture.slack.db.pool())
            .await
            .unwrap();
    assert!(
        serde_json::from_value::<AgentTriggerInvocationResult>(raw.clone()).is_err(),
        "legacy CP must fail closed on preparation"
    );
    assert!(!raw.to_string().contains("xoxb-token"));
    sqlx::query("UPDATE agent_triggers SET config=jsonb_set(config,'{message}','\"changed while retrying\"'::jsonb) WHERE id=$1").bind(fixture.trigger).execute(fixture.slack.db.pool()).await.unwrap();
    // Ordinary successful trigger dispatch also prunes delivery history. The
    // prepared path must retain that age-based contract without failing a send.
    sqlx::query("UPDATE agent_trigger_deliveries SET created_at=NOW()-interval '91 days' WHERE trigger_id=$1")
        .bind(fixture.trigger).execute(fixture.slack.db.pool()).await.unwrap();
    let first = fixture.invoke().await.unwrap();
    fixture.settled().await;
    let expired: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_trigger_deliveries WHERE trigger_id=$1 AND created_at < NOW()-interval '90 days'")
        .bind(fixture.trigger).fetch_one(fixture.slack.db.pool()).await.unwrap();
    assert_eq!(expired, 0, "prepared handoff skipped delivery retention");
    let again = fixture.invoke().await.unwrap();
    assert_eq!(first.session_id, again.session_id);
    assert_eq!(
        first.input_message_id,
        Some(MessageId::from_uuid(fixture.task))
    );
    assert_eq!(fixture.port.admitted.lock().unwrap().len(), 1);
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 1);
    let stamps = fixture.port.stamps.lock().unwrap();
    assert_eq!(stamps.len(), 2);
    assert_eq!(stamps[0], stamps[1]);
    let texts = fixture.port.texts.lock().unwrap();
    assert_eq!(texts[0], texts[1]);
    assert!(texts[0].starts_with("First "));
    drop(held);
}

#[tokio::test]
async fn audit_failure_rolls_back_handoff_then_stale_retry_cannot_reopen_completed_reply() {
    let fixture = Fixture::new().await;
    sqlx::raw_sql("CREATE FUNCTION reject_prepared_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.status='dispatched' THEN RAISE EXCEPTION 'injected audit failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_prepared_audit BEFORE INSERT ON agent_trigger_deliveries FOR EACH ROW EXECUTE FUNCTION reject_prepared_audit();").execute(fixture.slack.db.pool()).await.unwrap();
    assert!(fixture.invoke().await.is_err());
    let stale = fixture.prepared().await;
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM channel_pending_deliveries")
        .fetch_one(fixture.slack.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 0);
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 0);
    assert!(
        fixture
            .slack
            .db
            .scheduled_trigger_invocation(fixture.task, DEFAULT_ORG_ID, fixture.trigger)
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query("DROP TRIGGER reject_prepared_audit ON agent_trigger_deliveries")
        .execute(fixture.slack.db.pool())
        .await
        .unwrap();
    fixture.invoke().await.unwrap();
    fixture.settled().await;
    let agent = fixture
        .slack
        .db
        .get_agent(DEFAULT_ORG_ID, fixture.slack.context.agent_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    let (_, _, resolved) = resolve(
        &fixture.slack.db,
        &fixture.channels,
        None,
        &agent,
        stale.channel_id,
        &stale.binding_key,
        stale.message_id,
        None,
    )
    .await
    .unwrap();
    let mut message = InputMessage::user(stale.text.clone());
    message.metadata = Some(stale.metadata.clone());
    fixture
        .channels
        .host
        .send(
            &resolved,
            &stale.result.as_ref().unwrap().session_id.to_string(),
            message,
            stale.target.clone(),
        )
        .await
        .unwrap();
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.port.admitted.lock().unwrap().len(), 1);
    // A stale in-flight sender must fail closed after a missing task receipt;
    // it cannot downgrade this prepared occurrence into ordinary delivery.
    sqlx::query("DELETE FROM scheduled_trigger_invocations WHERE task_id=$1")
        .bind(fixture.task)
        .execute(fixture.slack.db.pool())
        .await
        .unwrap();
    let mut message = InputMessage::user(stale.text);
    message.metadata = Some(stale.metadata);
    assert!(
        fixture
            .channels
            .host
            .send(
                &resolved,
                &stale.result.unwrap().session_id.to_string(),
                message,
                stale.target,
            )
            .await
            .is_err()
    );
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM channel_pending_deliveries")
        .fetch_one(fixture.slack.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 0);
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stale_failure_waits_for_handoff_and_observes_its_completed_receipt() {
    let fixture = Fixture::new().await;
    fixture.port.lose_reply.store(true, Ordering::SeqCst);
    assert!(fixture.invoke().await.is_err());
    let prepared = fixture.prepared().await;
    let session = prepared.result.unwrap().session_id;
    let failed_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_trigger_deliveries WHERE trigger_id=$1 AND status='failed'",
    )
    .bind(fixture.trigger)
    .fetch_one(fixture.slack.db.pool())
    .await
    .unwrap();
    let db = fixture.slack.db.clone();
    let message = prepared.message_id;
    let channel = prepared.channel_internal_id;
    let (locked, wait_locked) = tokio::sync::oneshot::channel();
    let (release, wait_release) = tokio::sync::oneshot::channel();
    let winner = tokio::spawn(async move {
        crate::storage::transaction::scope(
            &db,
            async {
                assert_eq!(
                    db.lock_scheduled_channel_handoff(message, session, channel)
                        .await?,
                    Some(false)
                );
                let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                    .fetch_one(db.database().tx_pool())
                    .await?;
                locked.send(pid).unwrap();
                wait_release.await.unwrap();
                db.finish_scheduled_channel_handoff(message, session)
                    .await?;
                Ok::<_, anyhow::Error>(())
            },
            |error| error,
        )
        .await
        .unwrap();
    });
    let winner_pid = wait_locked.await.unwrap();
    let db = fixture.slack.db.clone();
    let agent = fixture.agent.clone();
    let trigger = fixture.trigger;
    let task = fixture.task;
    let mut stale = tokio::spawn(async move {
        super::super::scheduled_invocation::record_failed_attempt(
            &db,
            DEFAULT_ORG_ID,
            trigger,
            &agent,
            task,
            &CommandError::internal(anyhow::anyhow!("late lost admission reply")),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                completed = &mut stale => panic!("stale failure escaped the handoff row lock: {completed:?}"),
                blocked = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)))",
                ).bind(winner_pid).fetch_one(fixture.slack.db.pool()) => {
                    if blocked.unwrap() { break; }
                }
            }
            tokio::task::yield_now().await;
        }
    }).await.expect("stale failure did not wait for the handoff transaction");
    release.send(()).unwrap();
    winner.await.unwrap();
    let completed = stale.await.unwrap().unwrap();
    assert_eq!(completed.session_id, session);
    let failed_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_trigger_deliveries WHERE trigger_id=$1 AND status='failed'",
    )
    .bind(fixture.trigger)
    .fetch_one(fixture.slack.db.pool())
    .await
    .unwrap();
    assert_eq!(
        failed_before, failed_after,
        "stale worker appended failure after handoff"
    );
    let dispatched: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_trigger_deliveries WHERE trigger_id=$1 AND status='dispatched'",
    )
    .bind(fixture.trigger)
    .fetch_one(fixture.slack.db.pool())
    .await
    .unwrap();
    assert_eq!(dispatched, 1);
}
