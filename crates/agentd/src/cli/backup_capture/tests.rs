use crate::{
    NativeBackupReader, NativePrimary, StandardHost,
    node::{Node, NodeConfig},
    store::Store,
};
use axum::{body::Body, http::Request};
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, sync::Arc};
use tower::ServiceExt;

fn private() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    root
}
async fn ack(node: Arc<Node>, through: u64) -> u64 {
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
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    serde_json::from_slice::<crate::node::Proposed>(&bytes)
        .unwrap()
        .index
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_capture_cli_overlaps_host_guard_while_live_node_keeps_writing() {
    let parent = private();
    let root = parent.path().join("primary");
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&root).unwrap()
    );
    let primary = NativePrimary::initialize_empty(&uri).unwrap();
    let local = private();
    let node = Node::start(
        NodeConfig {
            shard: 0,
            node_id: 1,
            members: BTreeMap::from([(1, "127.0.0.1:1".into())]),
            data_dir: local.path().to_path_buf(),
            store: Store::open(&uri).unwrap(),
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
        Arc::new(StandardHost::new()),
    )
    .await
    .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "capture leader")
        .await
        .unwrap();
    let first = ack(node.clone(), 77).await;
    node.shipper
        .flush(first, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();

    let host = crate::storage::custody::TestBackupLease::open(&root.join(".custody"), true)
        .unwrap()
        .unwrap();
    let output = private();
    crate::cli::run_from(
        StandardHost::new(),
        [
            std::ffi::OsString::from("agentd"),
            "capture-backup".into(),
            "--store".into(),
            uri.clone().into(),
            "--output".into(),
            output.path().as_os_str().to_owned(),
            "--max-catalog-bytes".into(),
            "1048576".into(),
        ],
    )
    .await
    .unwrap();
    let receipt: crate::NativeBackupReceipt =
        serde_json::from_slice(&std::fs::read(output.path().join("capture.json")).unwrap())
            .unwrap();
    assert_eq!(
        receipt.collector_lock,
        hex::encode(host.stamp().unwrap()),
        "host and container must protect the same domain"
    );
    assert!(crate::storage::custody::TestBackupLease::open(&root.join(".custody"), false).is_err());
    let later = ack(node.clone(), 88).await;
    node.shipper
        .flush(later, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let reader = NativeBackupReader::open(&root, output.path()).unwrap();
    assert_eq!(
        reader.restore_prefix(0).await.unwrap().state.feed.acked,
        (77, 0)
    );
    assert_eq!(
        primary.inspect_prefix(0).await.unwrap().state.feed.acked,
        (88, 0)
    );
    drop(host);
    assert!(
        crate::storage::custody::TestBackupLease::open(&root.join(".custody"), false)
            .unwrap()
            .is_some()
    );
    node.raft.shutdown().await.unwrap();
    drop(node);
}
