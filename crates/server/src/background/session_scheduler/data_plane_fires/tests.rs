//! Real PostgreSQL and the shared channel host, with a scripted shard and
//! provider. Faults sit at the remote admission/host outbox/receipt boundaries.
use super::*;
use async_trait::async_trait;
use everruns_contracts::runtime::channel::{
    ChannelDeliveryAdapter, ChannelDriver, ChannelError, ChannelRequest, DeliveryContext,
    DeliveryResult, DeliveryTarget, Inbound, OutboundChannelMessage,
};
use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::PrincipalId;
use everruns_core::DEFAULT_ORG_ID;
use everruns_core::channel_runtime::{
    ChannelConfig, ChannelEventStream, ChannelHost, ChannelSessionPort, ChannelStore,
    DeliveryEvent, NewChannelSession, PendingDelivery, ResolvedChannel, SendOutcome,
};
use futures::StreamExt;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use uuid::Uuid;

struct Shard {
    input: String,
    accepted: AtomicBool,
    admissions: AtomicUsize,
    attempts: AtomicUsize,
    lose_reply: AtomicBool,
}

#[async_trait]
impl ChannelSessionPort for Shard {
    async fn create_session(&self, _: NewChannelSession) -> Result<String, ChannelError> {
        unreachable!("the scheduler names its existing session")
    }

    async fn send(
        &self,
        _: &ChannelConfig,
        _: &str,
        _: InputMessage,
    ) -> Result<SendOutcome, ChannelError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if !self.accepted.swap(true, Ordering::SeqCst) {
            self.admissions.fetch_add(1, Ordering::SeqCst);
        }
        if self.lose_reply.swap(false, Ordering::SeqCst) {
            return Err(ChannelError::Other(anyhow::anyhow!(
                "injected lost admission reply"
            )));
        }
        // Stable admission, including replay, is pending on the actual shard
        // endpoint. A retry retains the first identity, never a new turn.
        Ok(SendOutcome::Pending {
            input_message_id: self.input.clone(),
        })
    }

    async fn events(
        &self,
        _: &ChannelConfig,
        _: &str,
        _: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError> {
        let event = |sequence, event_type: &str, data: Value| DeliveryEvent {
            sequence: Some(sequence),
            event_type: event_type.into(),
            data,
            input_message_id: Some(self.input.clone()),
            turn_id: Some("logical-turn".into()),
            turn_traceparent: None,
        };
        Ok(futures::stream::iter([
            event(1, "turn.started", json!({})),
            event(
                2,
                "output.message.completed",
                json!({"message": {
                    "id": "reply", "content": [{"type": "text", "text": "Scheduled reply"}]
                }}),
            ),
            event(3, "turn.completed", json!({})),
        ])
        .boxed())
    }
}

struct Provider {
    db: Arc<StorageBackend>,
    input: String,
    posts: AtomicUsize,
}

#[async_trait]
impl ChannelDeliveryAdapter for Provider {
    fn platform(&self) -> &str {
        "test"
    }

    async fn deliver(&self, _: &OutboundChannelMessage, _: &DeliveryContext) -> DeliveryResult {
        let committed: bool = sqlx::query_scalar(
            "SELECT sent_at IS NOT NULL FROM dp_schedule_fires WHERE message_id = $1",
        )
        .bind(&self.input)
        .fetch_one(self.db.pool())
        .await
        .unwrap();
        assert!(
            committed,
            "provider writes must follow the fire receipt commit"
        );
        self.posts.fetch_add(1, Ordering::SeqCst);
        DeliveryResult::Ok
    }

    async fn send_ack(&self, _: &str, _: &str, _: &DeliveryContext) -> DeliveryResult {
        DeliveryResult::Ok
    }
}

#[async_trait]
impl ChannelDriver for Provider {
    async fn receive(&self, _: &ChannelRequest) -> Result<Inbound, ChannelError> {
        unreachable!("the scheduler uses proactive host.send")
    }
}

struct Fixture {
    db: Arc<StorageBackend>,
    cp: ControlPlane,
    fire: schedules::PendingFire,
    shard: Arc<Shard>,
    provider: Arc<Provider>,
    host: ChannelHost,
    channel: ResolvedChannel,
}

impl Fixture {
    async fn new() -> Self {
        let db = Arc::new(StorageBackend::test_database());
        let session = db.create_test_session().await;
        let agent = db.create_test_agent(DEFAULT_ORG_ID, Uuid::now_v7()).await;
        let channel = db
            .create_agent_channel(
                DEFAULT_ORG_ID,
                crate::storage::CreateAgentChannelRow {
                    agent_id: agent,
                    public_id: format!("appchan_{}", Uuid::now_v7().simple()),
                    channel_type: "slack".into(),
                    channel_config: json!({}),
                    channel_config_encrypted: None,
                    auth: None,
                    auth_encrypted: None,
                    enabled: true,
                    status: "live".into(),
                    virtual_user_id: None,
                    owner_principal_id: PrincipalId::from_seed(1).uuid(),
                    resolved_owner_user_id: None,
                },
            )
            .await
            .unwrap();
        db.bind_channel_session(channel.channel_id, "slack:channel:C1", session.uuid())
            .await
            .unwrap();
        let fire = schedules::PendingFire {
            message_id: MessageId::new().to_string(),
            org_id: DEFAULT_ORG_ID,
            session_id: session.to_string(),
            schedule_id: "schedule_test".into(),
            text: "Briefing".into(),
            metadata: json!({"source": "schedule"}),
            attempts: 1,
        };
        sqlx::query(
            "INSERT INTO dp_schedule_fires
            (message_id,org_id,session_id,schedule_id,text,metadata,attempts)
            VALUES ($1,$2,$3,$4,$5,$6,$7)",
        )
        .bind(&fire.message_id)
        .bind(fire.org_id)
        .bind(&fire.session_id)
        .bind(&fire.schedule_id)
        .bind(&fire.text)
        .bind(&fire.metadata)
        .bind(fire.attempts)
        .execute(db.pool())
        .await
        .unwrap();
        let shard = Arc::new(Shard {
            input: fire.message_id.clone(),
            accepted: AtomicBool::new(false),
            admissions: AtomicUsize::new(0),
            attempts: AtomicUsize::new(0),
            lose_reply: AtomicBool::new(false),
        });
        let provider = Arc::new(Provider {
            db: db.clone(),
            input: fire.message_id.clone(),
            posts: AtomicUsize::new(0),
        });
        let host = ChannelHost::builder(shard.clone())
            .store(Arc::new(crate::channels::host::PgChannelStore::new(
                db.clone(),
            )))
            .build();
        let channel = ResolvedChannel::messaging(
            ChannelConfig::new(channel.channel_id.to_string()),
            provider.clone(),
        );
        let cp = ControlPlane::from_env(db.clone());
        Self {
            db,
            cp,
            fire,
            shard,
            provider,
            host,
            channel,
        }
    }

    async fn send(&self) -> anyhow::Result<&'static str> {
        self.host
            .send(
                &self.channel,
                &self.fire.session_id,
                InputMessage::user(&self.fire.text),
                DeliveryTarget::new("C1", "thread"),
            )
            .await?;
        Ok("channel")
    }

    async fn state(&self) -> (bool, i64) {
        let sent = sqlx::query_scalar(
            "SELECT sent_at IS NOT NULL FROM dp_schedule_fires WHERE message_id=$1",
        )
        .bind(&self.fire.message_id)
        .fetch_one(self.db.pool())
        .await
        .unwrap();
        let pending = sqlx::query_scalar(
            "SELECT count(*) FROM channel_pending_deliveries WHERE input_message_id=$1",
        )
        .bind(&self.fire.message_id)
        .fetch_one(self.db.pool())
        .await
        .unwrap();
        (sent, pending)
    }

    async fn settled(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.provider.posts.load(Ordering::SeqCst) == 1
                    && self.state().await == (true, 0)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("one completed provider delivery");
    }
}

#[tokio::test]
async fn a_lost_shard_reply_remains_retriable_after_ten_attempts() {
    let fixture = Fixture::new().await;
    fixture.shard.lose_reply.store(true, Ordering::SeqCst);
    assert!(fixture.send().await.is_err());
    assert!(fixture.shard.accepted.load(Ordering::SeqCst));
    assert_eq!(fixture.state().await, (false, 0));
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 0);
    sqlx::query("UPDATE dp_schedule_fires SET attempts=10 WHERE message_id=$1")
        .bind(&fixture.fire.message_id)
        .execute(fixture.db.pool())
        .await
        .unwrap();
    let claims = schedules::claim_fires(&fixture.cp, 50).await.unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].attempts, 11);
    fixture.send().await.unwrap();
    fixture.settled().await;
    assert_eq!(fixture.shard.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.shard.admissions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failed_fire_receipt_rolls_back_outbox_before_provider_spawn() {
    let fixture = Fixture::new().await;
    sqlx::raw_sql(
        "CREATE FUNCTION reject_test_fire_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN RAISE EXCEPTION 'injected receipt failure'; END $$;
        CREATE TRIGGER reject_test_fire_receipt BEFORE UPDATE OF sent_at ON dp_schedule_fires
        FOR EACH ROW EXECUTE FUNCTION reject_test_fire_receipt();",
    )
    .execute(fixture.db.pool())
    .await
    .unwrap();
    assert!(fixture.send().await.is_err());
    assert!(fixture.shard.accepted.load(Ordering::SeqCst));
    assert_eq!(fixture.state().await, (false, 0));
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 0);
    sqlx::query("DROP TRIGGER reject_test_fire_receipt ON dp_schedule_fires")
        .execute(fixture.db.pool())
        .await
        .unwrap();
    fixture.send().await.unwrap();
    fixture.settled().await;
    // The worker loses the host's successful result before its outer marker
    // write, while the provider finishes and deletes pending. The handoff's
    // atomic marker still prevents a stale claim from reopening delivery.
    fixture.send().await.unwrap();
    assert_eq!(fixture.shard.attempts.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.shard.admissions.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.state().await, (true, 0));
}

#[tokio::test]
async fn concurrent_stale_claims_transfer_the_occurrence_once() {
    let fixture = Fixture::new().await;
    // Another channel in the same tenant cannot claim this occurrence just
    // because it can name the session and input identity.
    let unrelated_channel: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_channels
        (agent_id, public_id, channel_type, owner_principal_id)
        SELECT agent_id, $2, channel_type, owner_principal_id FROM agent_channels
        WHERE id=$1 RETURNING id",
    )
    .bind(Uuid::parse_str(&fixture.channel.config.name).unwrap())
    .bind(format!("appchan_{}", Uuid::now_v7().simple()))
    .fetch_one(fixture.db.pool())
    .await
    .unwrap();
    let store = crate::channels::host::PgChannelStore::new(fixture.db.clone());
    let wrong_binding = PendingDelivery {
        channel: unrelated_channel.to_string(),
        session_id: fixture.fire.session_id.clone(),
        input_message_id: fixture.fire.message_id.clone(),
        target: DeliveryTarget::new("C2", "unrelated"),
        after_sequence: 0,
    };
    assert!(matches!(
        store
            .handoff_pending(&wrong_binding, "unrelated", Duration::from_secs(60))
            .await,
        Err(ChannelError::Unauthorized(_))
    ));
    assert_eq!(fixture.state().await, (false, 0));
    let (first, stale) = tokio::join!(fixture.send(), fixture.send());
    first.unwrap();
    stale.unwrap();
    fixture.settled().await;
    assert_eq!(fixture.shard.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.shard.admissions.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.provider.posts.load(Ordering::SeqCst), 1);
}
