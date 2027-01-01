//! Store-only historical recovery through the actual CLI route. Synthetic only.
use super::*;

async fn timed(node: &Arc<crate::node::Node>, through: u64) -> (u64, i64) {
    let (_, last) = node
        .propose(crate::state::Command::Batch {
            commands: vec![
                crate::state::Command::FeedAcked {
                    through: (through, 0),
                },
                crate::state::Command::Reserve {
                    session: everruns_contracts::typed_id::SessionId::new(),
                    now_ms: 0,
                },
            ],
        })
        .await
        .unwrap();
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let at = node.shared.state.read().clock_ms;
    (last, at)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_pitr_persists_exact_point_across_interruption_and_restarts_as_writer() {
    let parent = tempfile::tempdir().unwrap();
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(parent.path().join("primary")).unwrap()
    );
    crate::NativePrimary::initialize_empty(&uri).unwrap();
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
        .current_leader(1, "source leader")
        .await
        .unwrap();
    let session = everruns_contracts::typed_id::SessionId::new();
    let mut image = crate::state::SessionState {
        generation: 1,
        ..Default::default()
    };
    image.authority.fence = 7;
    node.propose(crate::state::Command::Import {
        session,
        image: Box::new(image.clone()),
    })
    .await
    .unwrap();
    let (activated, _) = node
        .propose(crate::state::Command::Activate {
            session,
            generation: 1,
        })
        .await
        .unwrap();
    assert!(matches!(activated, crate::state::Response::Ok));
    let (_, at) = timed(&node, 99).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    image.authority.fence = 1 << 40;
    node.propose(crate::state::Command::Revert {
        session,
        image: Box::new(image),
        branch: 77,
        now_ms: 0,
    })
    .await
    .unwrap();
    let source_fence = node.shared.state.read().sessions[&session].authority.fence;
    assert!(source_fence > (1 << 40));
    let (last, later) = timed(&node, 200).await;
    assert!(later > at);
    node.raft.shutdown().await.unwrap();
    drop(node);
    old.close().unwrap(); // No local checkpoints/WAL are available to recovery.
    let members = BTreeMap::from([(2, "127.0.0.1:1".into())]);
    let prepared = primary
        .pause(0)
        .await
        .unwrap()
        .prepare_at(&members, 1 << 20, at)
        .await
        .unwrap();
    let preview = prepared.preview().await.unwrap();
    assert_eq!(preview.state.feed.acked, (99, 0));
    assert_eq!(preview.state.clock_ms, at);
    assert_eq!(
        preview.state.sessions[&session].authority.fence,
        source_fence + crate::restore::FENCE_GAP
    );
    assert_eq!(preview.state.last_applied.unwrap().index, last);
    let selected = preview.from.unwrap();
    drop(preview.state);
    drop(prepared); // Simulate caller loss after durable archive, before seeding.
    let reopened = crate::NativePrimary::open(&uri).unwrap();
    assert!(
        reopened
            .resume(0)
            .await
            .unwrap()
            .prepare_at(&members, 1 << 20, later)
            .await
            .is_err()
    );
    assert!(
        reopened
            .resume(0)
            .await
            .unwrap()
            .prepare(&members, 1 << 20)
            .await
            .is_err()
    );
    let same = reopened
        .resume(0)
        .await
        .unwrap()
        .prepare_at(&members, 1 << 20, at)
        .await
        .unwrap();
    assert_eq!(
        same.preview().await.unwrap().from.unwrap(),
        selected,
        "retry reuses the exact durable selected base"
    );
    drop(same);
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
    let mut requested = point(Some(1 << 20));
    requested.at = Some(at);
    let report = restore(
        &store,
        &TopologySource::File(topology),
        0,
        &BTreeMap::from([(2, next.path().to_path_buf())]),
        requested,
        false,
    )
    .await
    .unwrap();
    assert_eq!(report["incarnation"], 2);
    assert_eq!(report["profile"], "native-v2");
    assert_eq!(report["at_ms"], at);
    assert_eq!(report["last_index"], last);
    assert_eq!(
        crate::NativePrimary::open(&uri)
            .unwrap()
            .status(0)
            .await
            .unwrap()
            .last_handoff
            .unwrap()
            .selected_at_ms,
        Some(at),
        "completed receipt survives reopening without the old request/plan"
    );
    let node = crate::node::Node::start(
        config(next.path(), reopened.view().unwrap(), 2),
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(2, "recovered leader")
        .await
        .unwrap();
    assert_eq!(node.shared.state.read().feed.acked, (99, 0));
    let last = admitted(node.clone(), 300).await;
    node.shipper
        .flush(last, 2, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    assert_eq!(
        reopened.inspect_prefix(0).await.unwrap().state.feed.acked,
        (300, 0)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn historical_native_recovery_never_downgrades_a_committed_protocol() {
    let parent = tempfile::tempdir().unwrap();
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(parent.path().join("primary")).unwrap()
    );
    crate::NativePrimary::initialize_empty(&uri).unwrap();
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
        .current_leader(1, "source leader")
        .await
        .unwrap();
    let (_, at) = timed(&node, 99).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    node.finalize_protocol(2).await.unwrap();
    timed(&node, 200).await;
    assert_eq!(node.shared.state.read().active_protocol_version(), 2);
    node.raft.shutdown().await.unwrap();
    drop(node);
    old.close().unwrap();
    let members = BTreeMap::from([(2, "127.0.0.1:1".into())]);
    let error = match primary
        .pause(0)
        .await
        .unwrap()
        .prepare_at(&members, 1 << 20, at)
        .await
    {
        Ok(_) => panic!("cross-protocol point must not activate implicitly"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("crosses a committed protocol"));
    assert!(primary.status(0).await.unwrap().paused);
    primary.resume(0).await.unwrap().abort().await.unwrap();
    let prefix = primary.inspect_prefix(0).await.unwrap();
    assert_eq!(prefix.state.active_protocol_version(), 2);
    assert_eq!(prefix.state.feed.acked, (200, 0));
}
