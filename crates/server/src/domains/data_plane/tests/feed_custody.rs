//! Custody routing and legacy prefix receipts on real PostgreSQL.
use super::*;
use crate::domains::data_plane::event_tap as production_event_tap;
use crate::storage::transaction;
use base64::Engine as _;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::{Event, EventContext, TurnCompletedData};

fn pointer(session: SessionId, reference: bool) -> Record {
    serde_json::from_value(json!({"type":"Events","session_id":session,"from":1,"to":10,"types":["*"],
        "history_branch":if reference{Some(7)}else{None},"custody":if reference{Some(json!({"manifest_sha256":"ab".repeat(32)}))}else{None}})).unwrap()
}
fn batch(source: &str, records: Vec<FeedRecord>) -> FeedBatch {
    FeedBatch {
        data_plane: "dp-1".into(),
        source: source.into(),
        incarnation: 9,
        records,
    }
}
async fn finish_core(cp: &ControlPlane) {
    for _ in 0..16 {
        feed_worker::process_one(cp, &[], false).await.unwrap();
    }
}
async fn finish_effects(cp: &ControlPlane) {
    for _ in 0..16 {
        feed_worker::process_one(cp, &[], true).await.unwrap();
    }
}
async fn session(cp: &ControlPlane) -> SessionId {
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let session = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, session, harness, None, &[], None)
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn legacy_pointer_withholds_ack_and_finished_later_work_is_not_reenqueued() {
    let (cp, seen, _) = control_plane().await;
    let session = session(&cp).await;
    sqlx::query("INSERT INTO organizations(org_id,public_id,name) VALUES(3,$1,'Receipt sibling') ON CONFLICT DO NOTHING").bind(org_public(3)).execute(cp.db.pool()).await.unwrap();
    enable_org(&cp, 3, "dp-1").await.unwrap();
    let budgets = BudgetService::new(cp.db.clone());
    seen.lock()
        .reads
        .insert("events".into(), json!({"events":[],"more":false}));
    let mut later = record(2, usage("after-legacy", 1000));
    later.org_id = org_public(3);
    let input = batch(
        "legacy-prefix",
        vec![record(1, pointer(session, false)), later],
    );
    for _ in 0..2 {
        let ack = feed::ingest(&cp, &budgets, &[], input.clone())
            .await
            .unwrap();
        assert_eq!(ack.stored_through, (0, 0));
    }
    finish_core(&cp).await;
    // Pause the first org through the actual fenced retry path, then finish
    // its sibling's Usage effects. Source Ack still cannot cover either row.
    let paused = cp.db.dp_claim_feed(true).await.unwrap().unwrap();
    assert_eq!(paused.record.org_id, Some(ORG));
    transaction::scope(
        &cp.db,
        async {
            assert!(cp.db.dp_lock_feed_claim(&paused).await?);
            cp.db
                .dp_fail_feed_claim(&paused, "paused legacy reader")
                .await
        },
        |error| error,
    )
    .await
    .unwrap();
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let before:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM usage_journal WHERE source_type='data_plane'),(SELECT count(*) FROM dp_feed_inbox WHERE completed)").fetch_one(cp.db.pool()).await.unwrap();
    assert_eq!(before, (1, 1));
    let ack = feed::ingest(&cp, &budgets, &[], input.clone())
        .await
        .unwrap();
    assert_eq!(ack.stored_through, (0, 0));
    finish_core(&cp).await;
    let after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM usage_journal WHERE source_type='data_plane'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(after, 1);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    finish_effects(&cp).await;
    let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox WHERE completed")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        retained, 2,
        "completed receipts stay until source Ack can cover them"
    );
    let ack = feed::ingest(&cp, &budgets, &[], input.clone())
        .await
        .unwrap();
    assert_eq!(ack.stored_through, (2, 0));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let duplicate = feed::ingest(&cp, &budgets, &[], input).await.unwrap();
    assert_eq!(duplicate.stored_through, (2, 0));
    finish_core(&cp).await;
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id=$1")
        .bind(3i64)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 1000);
}

#[tokio::test]
async fn referenced_history_reads_use_the_original_plane_credentials_and_exact_feed_tuple() {
    use axum::extract::RawQuery;
    use axum::http::HeaderMap;
    let (cp, _, _) = control_plane().await;
    let session = session(&cp).await;
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let turn = TurnId::new();
    let event = Event::new(
        session,
        EventContext::turn(turn, MessageId::new()),
        serde_json::from_value::<TurnCompletedData>(
            json!({"turn_id":turn,"iterations":1,"duration_ms":1}),
        )
        .unwrap(),
    );
    let event = serde_json::to_value(event).unwrap();
    let row = json!({"id":event["id"],"sequence":1,"event_type":event["type"],"ts":event["ts"],"context":event["context"],"data":event["data"]});
    let observed = asked.clone();
    let app = Router::new().route(
        "/dp/v1/orgs/{org}/sessions/{session}/feed-events",
        axum::routing::get(move |headers: HeaderMap, RawQuery(query): RawQuery| {
            let asked = observed.clone();
            let row = row.clone();
            async move {
                assert_eq!(headers["authorization"], "Bearer original-plane-token");
                asked.lock().push(query.unwrap());
                Json(json!({"events":[row],"more":false}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    cp.db
        .dp_upsert_data_plane("dp-1", &url, &url)
        .await
        .unwrap();
    for (id, token) in [
        ("dp-1", "original-plane-token"),
        ("dp-2", "new-plane-token"),
    ] {
        if id == "dp-2" {
            cp.db
                .dp_upsert_data_plane(id, "http://127.0.0.1:1", "http://127.0.0.1:1")
                .await
                .unwrap();
        }
        credentials::configure(
            &cp,
            id,
            credentials::CredentialInput {
                dp_key: base64::engine::general_purpose::STANDARD.encode(seal::random_key()),
                token: token.into(),
            },
        )
        .await
        .unwrap();
    }
    let input = batch(
        "raw-shard-not-the-cp-cursor",
        vec![record(77, pointer(session, true))],
    );
    let budgets = BudgetService::new(cp.db.clone());
    let ack = feed::ingest_authenticated(
        &cp,
        &budgets,
        &[],
        input.clone(),
        "namespaced-cursor".into(),
    )
    .await
    .unwrap();
    assert_eq!(ack.stored_through, (77, 0));
    sqlx::query("UPDATE dp_orgs SET data_plane_id='dp-2' WHERE org_id=$1")
        .bind(ORG)
        .execute(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET deleted_at=now() WHERE id=$1")
        .bind(session)
        .execute(cp.db.pool())
        .await
        .unwrap();
    let page = production_event_tap::read_record_page(&cp, &input, &input.records[0], 1)
        .await
        .unwrap();
    assert_eq!(page.events.len(), 1);
    let query: std::collections::BTreeMap<String, String> =
        url::form_urlencoded::parse(asked.lock()[0].as_bytes())
            .into_owned()
            .collect();
    for (key, value) in [
        ("feed_source", "raw-shard-not-the-cp-cursor"),
        ("feed_incarnation", "9"),
        ("feed_index", "77"),
        ("feed_ordinal", "0"),
        ("history_branch", "7"),
    ] {
        assert_eq!(query[key], value);
    }
    assert_eq!(query["custody_sha256"], "ab".repeat(32));
    assert!(
        sqlx::query("DELETE FROM data_planes WHERE data_plane_id='dp-1'")
            .execute(cp.db.pool())
            .await
            .is_err(),
        "pending custody retains its original plane"
    );
    assert!(
        sqlx::query("DELETE FROM organizations WHERE org_id=$1")
            .bind(ORG)
            .execute(cp.db.pool())
            .await
            .is_err(),
        "organization deletion cannot cascade away acknowledged custody"
    );
    server.abort();
}

#[derive(Default)]
struct CompleteToolResult(std::sync::atomic::AtomicUsize);
#[async_trait::async_trait]
impl everruns_core::EventListener for CompleteToolResult {
    fn name(&self) -> &'static str {
        "CustomerTracing"
    }
    async fn on_event(&self, event: &Event) {
        if let everruns_core::EventData::ToolCompleted(data) = &event.data {
            let text = data.result.as_ref().unwrap()[0].as_text().unwrap();
            self.0
                .store(text.len(), std::sync::atomic::Ordering::SeqCst);
        }
    }
}
#[tokio::test]
async fn a_jumbo_tool_event_reaches_listener_and_warehouse_as_complete_payloads() {
    let store: crate::storage::blob_store::SharedBlobStore =
        Arc::new(crate::storage::blob_store::ObjectStoreBlobStore::in_memory());
    let (cp, seen, _) =
        control_plane_on(StorageBackend::test_database().with_blob_store(Some(store.clone())))
            .await;
    let session = session(&cp).await;
    warehouse::set(&cp.db, ORG, true).await.unwrap();
    let turn = TurnId::new();
    let data = everruns_core::ToolCompletedData::success(
        "large-tool".into(),
        "bash".into(),
        vec![everruns_core::ContentPart::text("x".repeat(17 << 20))],
        None,
    );
    let mut event = Event::new(session, EventContext::turn(turn, MessageId::new()), data);
    event.sequence = Some(1);
    let event = serde_json::to_value(event).unwrap();
    let row = json!({"id":event["id"],"sequence":1,"event_type":event["type"],"ts":event["ts"],"context":event["context"],"data":event["data"]});
    seen.lock()
        .reads
        .insert("feed-events".into(), json!({"events":[row],"more":false}));
    let input = batch("jumbo-custody", vec![record(1, pointer(session, true))]);
    let budgets = BudgetService::new(cp.db.clone());
    assert_eq!(
        feed::ingest(&cp, &budgets, &[], input)
            .await
            .unwrap()
            .stored_through,
        (1, 0)
    );
    finish_core(&cp).await;
    let complete = Arc::new(CompleteToolResult::default());
    let listeners: Vec<Arc<dyn everruns_core::EventListener>> = vec![complete.clone()];
    for _ in 0..8 {
        feed_worker::process_one(&cp, &listeners, true)
            .await
            .unwrap();
    }
    assert_eq!(
        complete.0.load(std::sync::atomic::Ordering::SeqCst),
        17 << 20
    );
    let hour = chrono::DateTime::parse_from_rfc3339(event["ts"].as_str().unwrap())
        .unwrap()
        .format("date=%Y-%m-%d/hour=%H")
        .to_string();
    let key = warehouse::key(&org_public(ORG), &hour, "jumbo-custody-page-1", 9, (1, 0));
    let compressed = store
        .get(&key)
        .await
        .unwrap()
        .expect("warehouse export is durably present");
    let mut decoder = flate2::read::GzDecoder::new(compressed.as_slice());
    let mut line = String::new();
    std::io::Read::read_to_string(&mut decoder, &mut line).unwrap();
    let exported: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(exported["id"], event["id"]);
    assert_eq!(
        exported["data"]["result"][0]["text"]
            .as_str()
            .unwrap()
            .len(),
        17 << 20
    );
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 0, "completion follows both full-payload effects");
}
