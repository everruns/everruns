use super::*;
use crate::packs::{PackBuilder, PackId};
use everruns_core::events::{EventContext, InputMessageData};
use std::time::Duration;

fn event(id: SessionId, sequence: i32, text: &str) -> Event {
    let mut event = Event::new(
        id,
        EventContext::empty(),
        InputMessageData::new(everruns_core::RuntimeMessage::user(text)),
    );
    event.sequence = Some(sequence);
    event
}
async fn fixture(events: Vec<Event>) -> (Store, SessionId, FeedQuery, SegRef) {
    let store = Store::open("memory://").unwrap();
    let session = events[0].session_id;
    let max = events
        .iter()
        .map(|e| {
            serde_json::to_vec(&row(e.clone()).unwrap().0)
                .unwrap()
                .len() as u64
        })
        .max()
        .unwrap();
    let mut pack = PackBuilder::new(PackId::new(1, 2, 3));
    let seg = pack.add(&events, 9).unwrap();
    store.put_pack(pack).await.unwrap();
    let manifest = Manifest {
        version: 1,
        source: "shard-1".into(),
        incarnation: 2,
        entries: vec![Entry {
            index: 20,
            ordinal: 3,
            org: "org-a".into(),
            session,
            branch: 9,
            from: seg.from,
            to: seg.to,
            types: vec!["input.message".into()],
            segments: vec![seg],
            segment_index: None,
            max_public_row_bytes: max,
        }],
    };
    let digest = store.put_event_manifest(manifest).await.unwrap();
    let query = FeedQuery {
        from: seg.from,
        to: seg.to,
        types: "input.message".into(),
        paged: Some(1),
        feed_source: Some("shard-1".into()),
        feed_incarnation: Some(2),
        feed_index: Some(20),
        feed_ordinal: Some(3),
        history_branch: Some(9),
        custody_sha256: Some(digest),
        ..Default::default()
    };
    (store, session, query, seg)
}

#[tokio::test]
async fn exact_original_feed_authority_reads_after_session_and_incarnation_are_gone() {
    let id = SessionId::new();
    let original = event(id, 1, "before restore");
    let original_id = original.id.to_string();
    let (store, id, query, _) = fixture(vec![original]).await;
    // Current history at the same sequence has different content and branch.
    store
        .put_segment(id, &[event(id, 1, "after restore")], 10)
        .await
        .unwrap();
    let page = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(page.page.events[0].id, original_id);
    assert!(read(&store, "org-b", id, &query).await.unwrap().is_none());
    let mut wrong = query.clone();
    wrong.feed_incarnation = Some(3);
    assert!(read(&store, "org-a", id, &wrong).await.unwrap().is_none());
    wrong = query.clone();
    wrong.feed_ordinal = Some(4);
    assert!(read(&store, "org-a", id, &wrong).await.unwrap().is_none());
    wrong = query.clone();
    wrong.history_branch = Some(10);
    assert!(read(&store, "org-a", id, &wrong).await.unwrap().is_none());
}

// Exercise the actual gateway retry loop, not just the read result or envelope.
#[tokio::test]
async fn gateway_refuses_unknown_manifest_promptly_and_retries_transient_manifest_failure() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt as _;

    let id = SessionId::new();
    let original = event(id, 1, "original custody");
    let original_id = original.id.to_string();
    let (store, id, query, seg) = fixture(vec![original]).await;
    store
        .put_segment(id, &[event(id, 1, "different current branch")], 10)
        .await
        .unwrap();
    let (store, faults) = store.with_test_faults("get:event-custody/:503:1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let data = tempfile::tempdir().unwrap();
    let node = crate::node::Node::start(
        crate::node::NodeConfig {
            shard: 0,
            node_id: 1,
            members: BTreeMap::from([(1, addr.clone())]),
            data_dir: data.path().to_path_buf(),
            store: store.clone(),
            memory_budget: 1 << 30,
            memory_limit: 0,
            raft_port_offset: 0,
            unload_idle: None,
            max_turns_per_node: 64,
            pressure_turns: 1024,
            snapshot_every: 100_000,
            keep_log: 256,
            executors: Default::default(),
            control_plane: None,
            services: Default::default(),
        },
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    // No bootstrap or live session: immutable authority is independent of both.
    let served = crate::api::router(node.clone());
    let mut servers = tokio::task::JoinSet::new();
    servers.spawn(async move { axum::serve(listener, served).await.unwrap() });
    let topology = tempfile::tempdir().unwrap();
    let path = topology.path().join("topology.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&crate::cluster::Topology {
            directory_shard: 0,
            shards: BTreeMap::from([(0, BTreeMap::from([(1, addr)]))]),
        })
        .unwrap(),
    )
    .unwrap();
    let gateway = crate::gateway::Gateway::new(crate::cluster::TopologySource::File(path));
    gateway.set_link_token(Some("custody-test-link".into()));
    let app = crate::gateway_dp::router(gateway);
    let request = |digest: &str| {
        Request::builder()
            .uri(format!(
                "/dp/v1/orgs/org-a/sessions/{id}/feed-events?feed_source=shard-1\
                 &feed_incarnation=2&feed_index=20&feed_ordinal=3&history_branch=9\
                 &custody_sha256={digest}&from=1&to=1&types=input.message&paged=1"
            ))
            .header("authorization", "Bearer custody-test-link")
            .body(Body::empty())
            .unwrap()
    };
    // A genuine 503 must still retry and read the exact original branch.
    let response = tokio::time::timeout(
        Duration::from_secs(2),
        app.clone()
            .oneshot(request(query.custody_sha256.as_deref().unwrap())),
    )
    .await
    .expect("transient manifest failure must recover through gateway retry")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(faults.remaining(), 0);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page["events"][0]["id"], original_id);

    let response = tokio::time::timeout(
        Duration::from_secs(2),
        app.oneshot(request(&"f".repeat(64))),
    )
    .await
    .expect("unknown manifest must return a refusal before gateway retry deadline")
    .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // A manifest that exists but lost its pack is still a storage error.
    store
        .inner
        .delete(&store.pack_key(seg.pack.unwrap()))
        .await
        .unwrap();
    let response = crate::deleted_history::page(
        axum::extract::State(node),
        axum::extract::Path(id.to_string()),
        axum::extract::Query(FeedQuery {
            org: Some("org-a".into()),
            ..query
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(response.0, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn missing_escrow_pack_never_uses_the_current_history_cover_fallback() {
    let id = SessionId::new();
    let (store, id, query, seg) = fixture(vec![event(id, 1, "old")]).await;
    store
        .put_segment(id, &[event(id, 1, "new")], 10)
        .await
        .unwrap();
    store
        .inner
        .delete(&store.pack_key(seg.pack.unwrap()))
        .await
        .unwrap();
    assert!(read(&store, "org-a", id, &query).await.is_err());
}

#[tokio::test]
async fn immutable_manifest_hash_detects_corruption_and_page_cannot_widen_authority() {
    let id = SessionId::new();
    let (store, id, mut query, _) = fixture(vec![event(id, 1, "a"), event(id, 2, "b")]).await;
    query.from = 2;
    let page = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(page.page.events.len(), 1);
    assert_eq!(page.page.events[0].sequence, 2);
    query.to = 3;
    assert!(read(&store, "org-a", id, &query).await.is_err());
    query.to = 2;
    query.types = "*".into();
    assert!(read(&store, "org-a", id, &query).await.is_err());
    query.types = "input.message".into();
    let hash = query.custody_sha256.as_deref().unwrap();
    store
        .put(
            store.key(&format!("event-custody/{hash}.json")),
            b"{}".to_vec(),
        )
        .await
        .unwrap();
    assert!(read(&store, "org-a", id, &query).await.is_err());
}

#[tokio::test]
async fn custody_pins_survive_sweep_without_any_current_session_or_snapshot() {
    let id = SessionId::new();
    let (store, id, query, _) = fixture(vec![event(id, 1, "custody")]).await;
    let now = chrono::Utc::now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000i64;
    let swept = store
        .sweep_packs(Duration::from_secs(0), now)
        .await
        .unwrap();
    assert_eq!(swept.deleted, 0);
    assert!(swept.kept >= 1);
    assert_eq!(
        read(&store, "org-a", id, &query)
            .await
            .unwrap()
            .unwrap()
            .page
            .events
            .len(),
        1
    );
}

#[tokio::test]
async fn one_seventeen_mib_row_is_valid_and_comes_alone_with_exact_public_row_bound() {
    let id = SessionId::new();
    let huge = event(id, 1, &"x".repeat(17 << 20));
    let bound = serde_json::to_vec(&row(huge.clone()).unwrap().0)
        .unwrap()
        .len() as u64;
    let (store, id, mut query, _) = fixture(vec![huge, event(id, 2, "small")]).await;
    let first = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(first.page.events.len(), 1);
    assert!(first.page.more);
    assert_eq!(first.max_row_bytes, Some(bound));
    query.from = 2;
    let second = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(second.page.events.len(), 1);
    assert!(!second.page.more);
}

#[test]
fn partial_context_and_object_paths_are_rejected_before_mutable_fallback() {
    let mut query = FeedQuery {
        feed_source: Some("shard-1".into()),
        ..Default::default()
    };
    assert!(query.immutable().is_err());
    query.feed_incarnation = Some(1);
    query.feed_index = Some(1);
    query.feed_ordinal = Some(0);
    query.history_branch = Some(0);
    query.custody_sha256 = Some("a".repeat(64));
    assert!(query.immutable().unwrap());
    query.feed_source = Some("../../other-fleet".into());
    assert!(query.immutable().is_err());
    assert!(!valid_hash(&"A".repeat(64)));
}

#[tokio::test]
async fn http_envelope_reports_exact_bytes_and_separate_canonical_row_bound() {
    let id = SessionId::new();
    let (store, id, query, _) = fixture(vec![event(id, 1, "payload")]).await;
    let page = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    let bound = page.max_row_bytes.unwrap();
    let response = crate::deleted_history::http_page(page).unwrap();
    let length: usize = response.headers()[axum::http::header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        response.headers()["x-everruns-feed-max-row-bytes"]
            .to_str()
            .unwrap(),
        bound.to_string()
    );
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(length, bytes.len());
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(body.get("max_row_bytes").is_none());
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn one_pointer_pages_hundreds_of_segment_descriptors_without_oversized_root_retry() {
    let id = SessionId::new();
    let (store, id, mut query, _) = fixture(vec![event(id, 1, "seed")]).await;
    let mut pack = PackBuilder::new(PackId::new(1, 2, 3));
    let mut refs = Vec::new();
    let mut max = 0u64;
    for sequence in 1..=300 {
        let event = event(id, sequence, "indexed");
        max = max.max(
            serde_json::to_vec(&row(event.clone()).unwrap().0)
                .unwrap()
                .len() as u64,
        );
        refs.push(pack.add(&[event], 9).unwrap());
    }
    store.put_pack(pack).await.unwrap();
    let mut previous = None;
    for chunk in refs.chunks(super::index::SEGMENTS_PER_INDEX) {
        previous = Some(
            store
                .put_event_index(previous, chunk.to_vec())
                .await
                .unwrap(),
        );
    }
    let manifest = Manifest {
        version: 1,
        source: "shard-1".into(),
        incarnation: 2,
        entries: vec![Entry {
            index: 20,
            ordinal: 3,
            org: "org-a".into(),
            session: id,
            branch: 9,
            from: 1,
            to: 300,
            types: vec!["input.message".into()],
            segments: Vec::new(),
            segment_index: previous,
            max_public_row_bytes: max,
        }],
    };
    assert!(
        serde_json::to_vec(&manifest).unwrap().len() < 1024,
        "root metadata remains constant"
    );
    query.custody_sha256 = Some(store.put_event_manifest(manifest).await.unwrap());
    query.to = 300;
    let all = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(all.page.events.len(), 300);
    assert!(!all.page.more);
    query.from = 128;
    let rest = read(&store, "org-a", id, &query).await.unwrap().unwrap();
    assert_eq!(rest.page.events.len(), 173);
    assert_eq!(rest.page.events[0].sequence, 128);
    let now = chrono::Utc::now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000i64;
    assert_eq!(
        store
            .sweep_packs(Duration::from_secs(0), now)
            .await
            .unwrap()
            .deleted,
        0
    );
    assert_eq!(
        read(&store, "org-a", id, &query)
            .await
            .unwrap()
            .unwrap()
            .page
            .events
            .len(),
        173
    );
}
