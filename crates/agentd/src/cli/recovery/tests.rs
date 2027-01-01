use super::*;

#[tokio::test]
async fn native_write_requires_capacity_bound_before_pause() {
    let parent = tempfile::tempdir().unwrap();
    let uri = format!(
        "native-v1+{}",
        url::Url::from_directory_path(parent.path().join("native")).unwrap()
    );
    let store = crate::store::Store::open(&uri).unwrap();
    let primary = store.native_profile.as_ref().unwrap();
    let point = RestorePoint {
        at: None,
        survivor: None,
        incarnation: None,
        native_max_body_bytes: None,
        native_expected_incarnation: Some(0),
    };
    let result = restore(
        &store,
        &TopologySource::File(parent.path().join("absent.json")),
        0,
        &BTreeMap::new(),
        point,
        false,
    )
    .await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("--native-max-body-bytes")
    );
    let status = primary.status(0).await.unwrap();
    assert!(!status.paused && !status.initialized);
}
fn private_cache() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn config(local: &std::path::Path, store: crate::store::Store, node: u64) -> NodeConfig {
    NodeConfig {
        shard: 0,
        node_id: node,
        members: BTreeMap::from([(node, "127.0.0.1:1".into())]),
        data_dir: local.to_path_buf(),
        store,
        memory_budget: 1 << 28,
        memory_limit: 0,
        raft_port_offset: 0,
        unload_idle: None,
        max_turns_per_node: 1,
        pressure_turns: 1,
        snapshot_every: 100_000,
        keep_log: 256,
        executors: Default::default(),
        control_plane: None,
        services: Default::default(),
    }
}
async fn admitted(node: Arc<crate::node::Node>, through: u64) -> u64 {
    use tower::ServiceExt;
    let reply = crate::api::router(node)
        .oneshot(
            axum::http::Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    serde_json::to_vec(&crate::state::Command::FeedAcked {
                        through: (through, 0),
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
    serde_json::from_slice::<crate::node::Proposed>(&body)
        .unwrap()
        .index
}
fn point(bound: Option<u64>) -> RestorePoint {
    RestorePoint {
        at: None,
        survivor: None,
        incarnation: None,
        native_max_body_bytes: bound,
        native_expected_incarnation: Some(0),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_cli_route_rebuilds_seeds_and_restarts_through_custody() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("primary");
    let uri = format!(
        "native-v1+{}",
        url::Url::from_directory_path(&root).unwrap()
    );
    let store = crate::store::Store::open(&uri).unwrap();
    let primary = store.native_profile.clone().unwrap();
    let old = private_cache();
    let node = crate::node::Node::start(
        config(old.path(), store.clone(), 1),
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "native source leader")
        .await
        .unwrap();
    let last = admitted(node.clone(), 99).await;
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    let found = primary.inspect_prefix(0).await.unwrap();
    assert_eq!(found.last, last);
    assert_eq!(found.state.feed.acked, (99, 0));
    drop(found);
    let next = private_cache();
    let topology = parent.path().join("topology.json");
    std::fs::write(
        &topology,
        serde_json::to_vec(
            &serde_json::json!({"directory_shard":0,"shards":{"0":{"2":"127.0.0.1:1"}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let target = BTreeMap::from([(2, next.path().to_owned())]);
    let report = restore(
        &store,
        &TopologySource::File(topology),
        0,
        &target,
        point(Some(1 << 20)),
        false,
    )
    .await
    .unwrap();
    assert_eq!(report["incarnation"], 2);
    assert_eq!(report["verified_seeds"], 1);
    assert_eq!(report["ready"], false);
    assert_eq!(report["excluded_partial_assemblies"], 0);
    let stale = restore(
        &store,
        &TopologySource::File(parent.path().join("topology.json")),
        0,
        &target,
        point(Some(1 << 20)),
        false,
    )
    .await;
    assert!(
        stale
            .unwrap_err()
            .to_string()
            .contains("source incarnation changed")
    );
    assert_eq!(primary.status(0).await.unwrap().incarnation, 2);
    assert!(!primary.status(0).await.unwrap().paused);

    assert_eq!(
        primary.inspect_prefix(0).await.unwrap().state.feed.acked,
        (99, 0)
    );
    let node = crate::node::Node::start(
        config(next.path(), primary.view().unwrap(), 2),
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(2, "native recovered leader")
        .await
        .unwrap();
    let last = admitted(node.clone(), 100).await;
    node.shipper
        .flush(last, 2, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    assert_eq!(
        primary.inspect_prefix(0).await.unwrap().state.feed.acked,
        (100, 0)
    );
}

mod pitr;
