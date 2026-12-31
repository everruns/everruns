//! Public opt-in API with the real Node/HTTP/rebuild paths, synthetic only.
mod cold;
mod stock_recovery;
use super::*;
use crate::store::ArchiveEncoding;
use axum::{body::Body, http::Request};
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;
fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
fn uri(path: &Path) -> String {
    format!("native-v1+{}", url::Url::from_directory_path(path).unwrap())
}
fn config(local: &Path, store: Store, node: u64) -> NodeConfig {
    NodeConfig {
        shard: 0,
        node_id: node,
        members: BTreeMap::from([(node, "127.0.0.1:1".into())]),
        data_dir: local.to_path_buf(),
        store,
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
    }
}
async fn propose(node: Arc<Node>, through: u64) -> u64 {
    let response = crate::api::router(node)
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&crate::state::Command::FeedAcked {
                        through: (through, 0),
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let data = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    serde_json::from_slice::<crate::node::Proposed>(&data)
        .unwrap()
        .index
}
#[test]
fn versioned_profile_never_adopts_or_repairs_a_legacy_namespace() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("legacy");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    std::fs::write(root.join("preserved"), b"synthetic").unwrap();
    assert!(NativePrimary::initialize_empty(&uri(&root)).is_err());
    assert!(NativePrimary::open(&uri(&root)).is_err());
    assert_eq!(std::fs::read(root.join("preserved")).unwrap(), b"synthetic");
    assert!(!root.join(".custody").exists());
    assert!(NativePrimary::open(url::Url::from_directory_path(&root).unwrap().as_str()).is_err());
    assert!(NativePrimary::initialize_empty("native-v1+s3://unsupported/new").is_err());
    let new = parent.path().join("new");
    let encoded = uri(&new);
    let primary = NativePrimary::initialize_empty(&encoded).unwrap();
    let parsed = url::Url::parse(&encoded).unwrap();
    assert!(
        object_store::parse_url_opts(&parsed, std::iter::empty::<(String, String)>()).is_err(),
        "legacy underlying parser has no downgrade for the versioned URI"
    );
    assert!(Store::open(&encoded).unwrap().native_profile.is_some());
    assert!(NativePrimary::open(&encoded).is_ok());
    assert!(primary.view().unwrap().native_custody);
    assert_eq!(
        Store::open("memory:///").unwrap().archive_encoding,
        ArchiveEncoding::Plain
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_profile_uses_real_entrypoint_and_reads_back_generation_handoff() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("native");
    let encoded = uri(&root);
    let primary = NativePrimary::initialize_empty(&encoded).unwrap();
    let empty = primary.status(0).await.unwrap();
    assert_eq!(empty.incarnation, 0);
    assert!(!empty.initialized && !empty.paused && empty.last_handoff.is_none());
    let local = private_dir();
    let cfg = config(local.path(), Store::open(&encoded).unwrap(), 1);
    let unbound = config(
        local.path(),
        backend::guarded(&primary.raw, &primary.catalog).unwrap(),
        1,
    );
    assert!(
        Node::start(unbound, Arc::new(crate::StandardHost::new()))
            .await
            .is_err(),
        "fresh local cache must not bypass the native constructor"
    );
    assert!(!local.path().join("wal").exists());
    let node = Node::start(cfg, Arc::new(crate::StandardHost::new()))
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "public native leader")
        .await
        .unwrap();
    assert!(
        primary.pause(0).await.is_err(),
        "live owner must block recovery"
    );
    assert!(!primary.status(0).await.unwrap().paused);
    let last = propose(node.clone(), 99).await;
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    local.close().unwrap();
    let paused = primary.pause(0).await.unwrap();
    assert!(primary.status(0).await.unwrap().paused);
    paused.abort().await.unwrap();
    assert!(!primary.status(0).await.unwrap().paused);
    let paused = primary.pause(0).await.unwrap();
    assert_eq!(
        paused.restore_prefix().await.unwrap().state.feed.acked,
        (99, 0)
    );
    drop(paused);
    assert!(
        primary.status(0).await.unwrap().paused,
        "drop must preserve durable pause"
    );
    let paused = NativePrimary::open(&encoded)
        .unwrap()
        .resume(0)
        .await
        .unwrap();
    let prepared = paused
        .prepare(&BTreeMap::from([(2, "127.0.0.1:1".into())]), 1 << 20)
        .await
        .unwrap();
    assert_eq!(prepared.preview().await.unwrap().state.incarnation, 2);
    let fresh = private_dir();
    let seeded = prepared
        .seed(&BTreeMap::from([(2, fresh.path().to_path_buf())]))
        .await
        .unwrap();
    assert_eq!(seeded.verified_seed_count(), 1);
    let active = seeded.activate().await.unwrap();
    assert_eq!(active.verified_seeds, 1);
    assert_eq!(active.handoff.previous_incarnation, 0);
    assert_eq!(active.handoff.incarnation, 2);
    assert_eq!(active.handoff.log_index, last);
    let readback = NativePrimary::open(&encoded)
        .unwrap()
        .status(0)
        .await
        .unwrap();
    assert!(!readback.paused);
    assert_eq!(readback.last_handoff, Some(active.handoff.clone()));
    assert!(
        primary.resume(0).await.is_err(),
        "completed generation must not be blindly dispatched again"
    );
    let cfg = config(fresh.path(), active.primary.view().unwrap(), 2);
    let node = active
        .primary
        .start_node(
            cfg,
            Arc::new(crate::StandardHost::new()),
            super::super::ArchiveCadence::spaced(std::time::Duration::from_secs(3600)).unwrap(),
        )
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(2, "public rebuilt leader")
        .await
        .unwrap();
    assert_eq!(node.shared.state.read().incarnation, 2);
    assert_eq!(node.shared.state.read().feed.acked, (99, 0));
    let last = propose(node.clone(), 100).await;
    node.shipper
        .flush(last, 2, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_online_fence_preserves_partial_state_and_never_retries_domain_command() {
    let parent = tempfile::tempdir().unwrap();
    let encoded = uri(&parent.path().join("native"));
    let store = Store::open(&encoded).unwrap();
    let primary = NativePrimary::open(&encoded).unwrap();
    let local = private_dir();
    let node = Node::start(
        config(local.path(), store, 1),
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "fence leader")
        .await
        .unwrap();
    let producer = node.wal.custody().unwrap().producer(
        primary.raw.clone(),
        node.raft.clone(),
        node.raft_threads.handle(),
    );
    let session = everruns_contracts::typed_id::SessionId::new();
    let frames: Vec<_> = producer
        .prepare(crate::state::Command::Import {
            session,
            image: Box::new(crate::state::SessionState {
                generation: 1,
                definition: Arc::new(serde_json::json!({"synthetic":"x".repeat(40_000)})),
                ..Default::default()
            }),
        })
        .await
        .unwrap()
        .collect();
    assert!(frames.len() > 1);
    let id = match frames[0] {
        crate::state::Command::Part { id, .. } => id,
        _ => panic!("expected framed command"),
    };
    let (_, first) = producer.write(frames[0].clone()).await.unwrap();
    assert!(
        primary.reconcile_intent(0, id).await.is_err(),
        "partial multipart cannot transfer custody"
    );
    assert_eq!(
        primary.intent_phase(0, id).await.unwrap(),
        Some(super::super::catalog::Phase::Queued)
    );
    let other = NativePrimary::initialize_empty(&uri(&parent.path().join("other"))).unwrap();
    assert!(
        other.fence_intent(&node, id).await.is_err(),
        "other namespace cannot fence this Node"
    );
    let wrong_local = private_dir();
    assert!(
        other
            .start_node(
                config(wrong_local.path(), primary.view().unwrap(), 2),
                Arc::new(crate::StandardHost::new()),
                Default::default(),
            )
            .await
            .is_err(),
        "equal logical prefixes cannot bind another physical namespace"
    );
    assert!(!wrong_local.path().join("wal").exists());
    let barrier = primary.fence_intent(&node, id).await.unwrap();
    assert!(barrier > first);
    assert_eq!(
        primary.intent_phase(0, id).await.unwrap(),
        Some(super::super::catalog::Phase::Retired)
    );
    assert!(producer.write(frames[1].clone()).await.is_err());
    assert!(
        node.shared.state.read().parts.contains_key(&id),
        "fence cannot fabricate domain outcome or prune assembly"
    );
    assert!(!node.shared.state.read().sessions.contains_key(&session));
    assert!(propose(node.clone(), 77).await > barrier);
    node.raft.shutdown().await.unwrap();
}

#[test]
fn normal_uri_validates_cadence_before_creating_a_namespace() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("native");
    let encoded = uri(&path);
    for query in [
        "unknown=1",
        "archive_every_secs=899",
        "archive_every_secs=86401",
        "archive_every_secs=3600&archive_every_secs=7200",
    ] {
        assert!(Store::open(&format!("{encoded}?{query}")).is_err());
        assert!(!path.exists());
    }
    let store = Store::open(&format!("{encoded}?archive_every_secs=3600"))
        .unwrap()
        .with_cache(1024 * 1024);
    assert!(store.native_profile.is_some());
    assert!(store.native_custody);
    assert_eq!(store.archive_encoding, ArchiveEncoding::Zstd);
}

#[test]
fn encoded_native_file_uri_uses_exactly_one_private_namespace() {
    let parent = tempfile::tempdir().unwrap();
    let name = "native space ü";
    let root = parent.path().join(name);
    let store = Store::open(&uri(&root)).unwrap();
    assert!(store.native_custody);
    assert_eq!(std::fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    let names: Vec<_> = std::fs::read_dir(parent.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from(name)]);
}

#[tokio::test]
async fn v2_backup_contract_is_explicit_and_cannot_be_opened_as_v1_or_initialized_by_config_flip() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("prepared");
    let v2 = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&root).unwrap()
    );
    assert!(Store::open(&v2).is_err());
    assert!(!root.exists());
    let primary = NativePrimary::initialize_empty(&v2).unwrap();
    assert!(Store::open(&v2).is_ok());
    assert!(NativePrimary::open(&uri(&root)).is_err());
    assert!(
        object_store::parse_url_opts(
            &url::Url::parse(&v2).unwrap(),
            std::iter::empty::<(String, String)>()
        )
        .is_err(),
        "old generic URI parser must reject v2 rather than silently open it as legacy"
    );
    let output = private_dir();
    let capture = primary
        .capture_backup(output.path(), 1 << 20)
        .await
        .unwrap();
    capture.check().unwrap();
    drop(capture);
    let other = parent.path().join("v1");
    let v1 = NativePrimary::initialize_empty(&uri(&other)).unwrap();
    assert!(
        v1.capture_backup(private_dir().path(), 1 << 20)
            .await
            .is_err(),
        "v1 cannot advertise a backup contract against mixed old collectors"
    );
    std::fs::write(
        root.join(".native-preparation-pending"),
        b"owned preparation",
    )
    .unwrap();
    assert!(
        Store::open(&v2).is_err(),
        "partial copied data can never become an empty serving group"
    );
}
