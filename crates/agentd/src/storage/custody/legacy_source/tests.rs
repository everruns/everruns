use super::*;
use crate::{
    StandardHost,
    node::{Node, NodeConfig},
};
use axum::{body::Body, http::Request};
use std::{
    collections::BTreeMap,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
};
use tower::ServiceExt;

#[test]
fn stock_quiescence_refuses_a_running_process_and_keeps_its_kernel_owner() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
    let first = StockQuiescence::acquire(data.path()).unwrap();
    assert!(StockQuiescence::acquire(data.path()).is_err());
    let worker = first.clone();
    drop(first);
    assert!(StockQuiescence::acquire(data.path()).is_err());
    drop(worker);
    assert!(StockQuiescence::acquire(data.path()).is_ok());
}

async fn stopped_legacy_fixture() -> (tempfile::TempDir, NodeConfig) {
    let data = tempfile::tempdir().unwrap();
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
    let app_owner = StockQuiescence::acquire(data.path()).unwrap();
    let agentd = data.path().join("agentd");
    std::fs::create_dir(&agentd).unwrap();
    let local = agentd.join("node");
    std::fs::create_dir(&local).unwrap();
    let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: BTreeMap::from([(0, members.clone())]),
    };
    std::fs::write(
        agentd.join("topology.json"),
        serde_json::to_vec(&topology).unwrap(),
    )
    .unwrap();
    let primary_path = data.path().join("store");
    std::fs::create_dir(&primary_path).unwrap();
    let raw = Store::open(
        url::Url::from_directory_path(&primary_path)
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let node = Node::start(
        NodeConfig {
            shard: 0,
            node_id: 1,
            members,
            data_dir: local.clone(),
            store: raw,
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
        .current_leader(1, "legacy source leader")
        .await
        .unwrap();
    let response = crate::api::router(node.clone())
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&crate::state::Command::FeedAcked { through: (77, 0) })
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let index = serde_json::from_slice::<crate::node::Proposed>(&body)
        .unwrap()
        .index;
    node.shipper
        .flush(index, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let blocked = data.path().join("not-created");
    assert!(
        LegacySource::inspect(data.path(), &blocked, 1 << 30)
            .await
            .is_err()
    );
    assert!(!blocked.exists());
    let cfg = node.cfg.clone();
    let (meta, body, incarnation, clock) = {
        let state = node.shared.state.read();
        (
            crate::sm::Meta {
                last_log_id: state.last_applied,
                last_membership: state.membership.clone(),
                snapshot_id: "fixture-archived-base".into(),
            },
            bytes::Bytes::from(serde_json::to_vec(&*state).unwrap()),
            state.incarnation,
            state.clock_ms,
        )
    };
    cfg.store
        .put_snapshot(
            0,
            &meta.snapshot_id,
            incarnation,
            meta.last_log_id.unwrap().index,
            clock,
            crate::sm::archived_parts(&meta, body).unwrap(),
        )
        .await
        .unwrap();
    node.checkpoint_legacy_migration().await.unwrap();
    drop(node);
    drop(app_owner);
    (data, cfg)
}

async fn stopped_rebuilt_legacy_fixture() -> (tempfile::TempDir, NodeConfig) {
    let (data, cfg) = stopped_legacy_fixture().await;
    let owner = StockQuiescence::acquire(data.path()).unwrap();
    let previous = data.path().join("agentd/previous");
    std::fs::rename(&cfg.data_dir, &previous).unwrap();
    let rebuilt = crate::restore::rebuild(
        &cfg.store,
        0,
        &cfg.members,
        &BTreeMap::from([(1, cfg.data_dir.clone())]),
        None,
        Some(&previous),
    )
    .await
    .unwrap();
    assert!(rebuilt.incarnation > 0);
    let node = Node::start(cfg.clone(), Arc::new(StandardHost::new()))
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "rebuilt legacy leader")
        .await
        .unwrap();
    assert_eq!(node.shared.state.read().incarnation, rebuilt.incarnation);
    assert_eq!(node.shared.state.read().feed.acked, (77, 0));
    node.checkpoint_legacy_migration().await.unwrap();
    drop(node);
    drop(owner);
    (data, cfg)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_stopped_legacy_source_uses_copied_cache_and_refuses_uncommitted_tail() {
    let (data, cfg) = stopped_legacy_fixture().await;
    let local = cfg.data_dir;
    let copy = data.path().join("source-inspection");
    std::fs::create_dir(&copy).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).unwrap();
    let source = LegacySource::inspect(data.path(), &copy, 1 << 30)
        .await
        .unwrap();
    assert_eq!(source.state().state.feed.acked, (77, 0));
    assert_eq!(source.state().state.last_applied, Some(source.committed()));
    assert!(source.check().is_ok());
    assert_eq!(
        source.members(),
        &BTreeMap::from([(1, "127.0.0.1:1".to_owned())])
    );
    assert!(source.primary().snapshot_copies(0).await.is_ok());
    let committed = source.committed();
    drop(source);
    // Synthetic fixture only: add a durable but never committed cache entry.
    // A storage migration cannot promote it merely because survivor restore can.
    let wal = crate::wal::Wal::open(local.join("wal")).unwrap();
    crate::wal::tests::append_durable(
        &wal,
        vec![crate::types::Entry {
            log_id: openraft::LogId::new(committed.leader_id, committed.index + 1),
            payload: openraft::EntryPayload::Normal(crate::state::Command::FeedAcked {
                through: (999, 0),
            }),
        }],
    )
    .await;
    drop(wal);
    let rejected = data.path().join("rejected-inspection");
    std::fs::create_dir(&rejected).unwrap();
    std::fs::set_permissions(&rejected, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        LegacySource::inspect(data.path(), &rejected, 1 << 30)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_migration_refuses_a_prior_native_candidate_before_creating_another() {
    use crate::storage::custody::profile::legacy_migration::StagedLegacy;
    let (data, _) = stopped_legacy_fixture().await;
    let prior = data
        .path()
        .join(format!("store/.native-v2-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&prior).unwrap();
    std::fs::write(prior.join("preserved"), b"partial owned preparation").unwrap();
    let inspection = data.path().join("source-inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inspection)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &inspection, 1 << 30)
        .await
        .unwrap();
    let next = data
        .path()
        .join(format!("store/.native-v2-{}", uuid::Uuid::new_v4()));
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&next).unwrap()
    );
    assert!(StagedLegacy::prepare(source, &uri, 1 << 20).await.is_err());
    assert!(
        !next.exists(),
        "a rejected retry must not allocate another namespace"
    );
    assert_eq!(
        std::fs::read(prior.join("preserved")).unwrap(),
        b"partial owned preparation"
    );
    assert!(!data.path().join("store/.native-profile-v1.json").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migration_preserves_claimed_but_unused_legacy_incarnations() {
    use crate::storage::custody::profile::legacy_migration::StagedLegacy;
    let (data, cfg) = stopped_legacy_fixture().await;
    let reserved = cfg.store.claim_incarnation(0, 23).await.unwrap();
    assert_eq!(reserved, 23);
    let inspection = data.path().join("source-inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inspection)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &inspection, 1 << 30)
        .await
        .unwrap();
    let incarnation = source.state().state.incarnation;
    let operation = uuid::Uuid::new_v4();
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(data.path().join(format!("store/.native-v2-{operation}")))
            .unwrap()
    );
    let stage = StagedLegacy::prepare(source, &uri, 1 << 20).await.unwrap();
    let cache = data.path().join(format!("agentd/.native-node-{operation}"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&cache)
        .unwrap();
    let seeded = stage.seed(&cache).await.unwrap();
    seeded.map_cache(data.path(), operation, false).unwrap();
    let primary = seeded
        .finish_stock(
            data.path(),
            operation,
            &format!("native-v2+file:///data/store/.native-v2-{operation}"),
        )
        .unwrap();
    assert_eq!(
        primary.inspect_prefix(0).await.unwrap().state.incarnation,
        incarnation,
        "storage migration must not itself allocate a new generation"
    );
    let prepared = primary
        .pause(0)
        .await
        .unwrap()
        .prepare(&BTreeMap::from([(1, "127.0.0.1:1".into())]), 1 << 20)
        .await
        .unwrap();
    assert!(
        prepared.preview().await.unwrap().state.incarnation > reserved,
        "native recovery must not reuse a reserved legacy generation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_source_migration_preserves_state_and_restarts_without_legacy_cache() {
    use crate::storage::custody::profile::{NativePrimary, legacy_migration::StagedLegacy};
    for (rebuilt, cut) in [false, true]
        .into_iter()
        .flat_map(|rebuilt| (1..=3).map(move |cut| (rebuilt, cut)))
    {
        let (data, mut cfg) = if rebuilt {
            stopped_rebuilt_legacy_fixture().await
        } else {
            stopped_legacy_fixture().await
        };
        let copy = data.path().join("source-inspection");
        std::fs::create_dir(&copy).unwrap();
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).unwrap();
        let source = LegacySource::inspect(data.path(), &copy, 1 << 30)
            .await
            .unwrap();
        let applied = source.committed();
        let incarnation = source.state().state.incarnation;
        let protocol = source.state().state.active_protocol_version;
        let operation = uuid::Uuid::new_v4();
        let uri = format!(
            "native-v2+{}",
            url::Url::from_directory_path(
                data.path().join(format!("store/.native-v2-{operation}"))
            )
            .unwrap()
        );
        let prepared_stage = StagedLegacy::prepare(source, &uri, 1 << 20).await;
        if rebuilt {
            let error = prepared_stage
                .err()
                .expect("unwitnessed old lineage must not activate");
            assert!(error.to_string().contains("separately witnessed lineage"));
            assert!(!data.path().join("store/.native-profile-v1.json").exists());
            assert!(data.path().join("agentd/node").is_dir());
            continue;
        }
        let stage = prepared_stage.unwrap();
        assert!(
            NativePrimary::open(&uri).is_err(),
            "half a migration must not start a writer"
        );
        let cache = data.path().join(format!("agentd/.native-node-{operation}"));
        std::fs::create_dir(&cache).unwrap();
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
        let seeded = stage.seed(&cache).await.unwrap();
        let selected_uri = format!("native-v2+file:///data/store/.native-v2-{operation}");
        if cut == 1 {
            assert!(seeded.map_cache(data.path(), operation, true).is_err());
        } else {
            seeded.map_cache(data.path(), operation, false).unwrap();
        }
        if cut == 3 {
            seeded
                .publish_stock(data.path(), operation, &selected_uri)
                .unwrap();
        }
        assert!(NativePrimary::open(&uri).is_err());
        drop(seeded); // Process-loss cut: all preparation capabilities are gone.
        let copy = data.path().join("source-reinspection");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&copy)
            .unwrap();
        let source = LegacySource::inspect_preserved(data.path(), &copy, 1 << 30, operation)
            .await
            .unwrap();
        let seeded = StagedLegacy::resume_seeded(source, &uri, data.path(), operation)
            .await
            .unwrap();
        seeded.map_cache(data.path(), operation, false).unwrap();
        let cache = data.path().join("agentd/node");
        let selected_before = std::fs::read(data.path().join("store/.native-profile-v1.json")).ok();
        assert_eq!(selected_before.is_some(), cut == 3);
        assert!(
            seeded
                .publish_stock(data.path(), uuid::Uuid::new_v4(), &selected_uri)
                .is_err()
        );
        assert_eq!(
            std::fs::read(data.path().join("store/.native-profile-v1.json")).ok(),
            selected_before,
            "a wrong operation cannot create or replace the selected profile"
        );
        seeded
            .publish_stock(data.path(), operation, &selected_uri)
            .unwrap();
        // Optional isolated cross-repository consumer check. Only a local
        // verifier CLI is executed; normal CI needs no deployment checkout,
        // credentials, network, provider or production data.
        let verifier = std::env::var_os("EVERRUNS_NATIVE_HOST_VERIFIER");
        let verify = || {
            std::process::Command::new("python3")
                .arg(verifier.as_ref().unwrap())
                .args(["profile", "--data-root"])
                .arg(data.path())
                .output()
                .unwrap()
        };
        if verifier.is_some() {
            assert!(
                !verify().status.success(),
                "host must refuse pending preparation"
            );
        }
        assert!(
            NativePrimary::open(&uri).is_err(),
            "profile publication alone cannot clear pending preparation"
        );
        let record: serde_json::Value = serde_json::from_slice(
            &std::fs::read(data.path().join("store/.native-profile-v1.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(record["store_uri"], selected_uri);
        assert_eq!(record["operation"], operation.to_string());
        let mapped = std::fs::symlink_metadata(&cache).unwrap();
        assert_eq!(record["cache"]["dev"], mapped.dev());
        assert_eq!(record["cache"]["ino"], mapped.ino());
        assert_eq!(record["logical_store"].as_str().unwrap().len(), 32);
        let primary = seeded
            .finish_stock(data.path(), operation, &selected_uri)
            .unwrap();
        if verifier.is_some() {
            let output = verify();
            assert!(
                output.status.success(),
                "completed host-profile consumer refused"
            );
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                selected_uri
            );
            println!(
                "{}",
                serde_json::json!({"kind":"stock-native-profile-paired-consumer","rebuilt_source":rebuilt,"crash_cut":cut,"pending_refused":true,"completed_accepted":true})
            );
        }
        let restored = primary.inspect_prefix(0).await.unwrap();
        assert_eq!(restored.state.last_applied, Some(applied));
        assert_eq!(restored.state.feed.acked, (77, 0));
        assert_eq!(restored.state.incarnation, incarnation);
        assert_eq!(restored.state.active_protocol_version, protocol);
        drop(restored);
        assert!(NativePrimary::open(&uri).is_ok());
        cfg.data_dir = cache;
        cfg.store = primary.view().unwrap();
        let node = Node::start(cfg, Arc::new(StandardHost::new()))
            .await
            .unwrap();
        // The selected migrated registry is initialized: no bootstrap/rebuild or
        // original checkpoint/WAL participates in this new cache's first election.
        node.raft
            .wait(Some(std::time::Duration::from_secs(5)))
            .current_leader(1, "migrated source leader")
            .await
            .unwrap();
        let (_, next) = node
            .propose(crate::state::Command::FeedAcked { through: (88, 0) })
            .await
            .unwrap();
        node.shipper
            .flush(next, incarnation, || *node.shared.applied.borrow())
            .await
            .unwrap();
        assert_eq!(node.shared.state.read().feed.acked, (88, 0));
        assert_eq!(node.shared.state.read().active_protocol_version, protocol);
        node.raft.shutdown().await.unwrap();
        drop(node);
        let latest = primary.inspect_prefix(0).await.unwrap();
        assert_eq!(latest.state.feed.acked, (88, 0));
        // Frozen legacy bytes are still independently recoverable at the original
        // admitted value. Never restart a legacy writer against either copy.
        let raw = Store::open(
            url::Url::from_directory_path(data.path().join("store"))
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let old = crate::restore::with_survivor(&raw, 0, &copy).await.unwrap();
        assert_eq!(old.state.feed.acked, (77, 0));
        drop(latest);
        drop(primary);
        let inspection = data.path().join("completed-reinspection");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&inspection)
            .unwrap();
        let source = LegacySource::inspect_preserved(data.path(), &inspection, 1 << 30, operation)
            .await
            .unwrap();
        assert!(
            StagedLegacy::resume_seeded(source, &uri, data.path(), operation)
                .await
                .is_err(),
            "a completed activation cannot replay initial preparation"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn survivor_checkpoint_cannot_conceal_a_lost_final_archive_range() {
    use crate::storage::custody::profile::legacy_migration::StagedLegacy;
    use object_store::ObjectStoreExt;
    let (data, cfg) = stopped_legacy_fixture().await;
    let copy = data.path().join("history-inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&copy)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &copy, 1 << 30)
        .await
        .unwrap();
    source.verify_archived_boundary().await.unwrap();
    let committed = source.committed();
    let incarnation = source.state().state.incarnation;
    let ranges = cfg.store.shipped(0, incarnation).await.unwrap();
    let (first, last) = ranges
        .into_iter()
        .find(|(first, last)| *first <= committed.index && committed.index <= *last)
        .expect("synthetic committed boundary must have a shipped range");
    // Fixture-only corruption after the independent stopped-cache witness.
    // The final checkpoint survives; object listing alone cannot reveal loss.
    let tail = cfg.store.log_key(0, incarnation, first, last);
    cfg.store.inner.delete(&tail).await.unwrap();
    assert!(source.verify_archived_boundary().await.is_err());
    let operation = uuid::Uuid::new_v4();
    let target = data.path().join(format!("store/.native-v2-{operation}"));
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&target).unwrap()
    );
    assert!(StagedLegacy::prepare(source, &uri, 1 << 20).await.is_err());
    assert!(
        !target.exists(),
        "lost legacy history must stop before target creation"
    );
    // Verify the intact cache still is a readable survivor, rather than an
    // unrelated failure in source inspection making the gate appear safe.
    let restored = crate::restore::with_survivor(&cfg.store, 0, &cfg.data_dir)
        .await
        .unwrap();
    assert_eq!(restored.state.last_applied, Some(committed));
    assert_eq!(restored.state.feed.acked, (77, 0));
}

pub(crate) mod historical;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preserved_unstarted_cli_preparation_cannot_hide_new_legacy_writes() {
    use crate::storage::custody::profile::legacy_migration::StagedLegacy;
    use crate::{NativePrimary, state::Command};
    use std::time::Duration;
    let (data, cfg, session, _, _, _, _) = historical::fixture().await;
    let previous = uuid::Uuid::new_v4();
    let target = data.path().join(format!("store/.native-v2-{previous}"));
    let inspection = data.path().join("inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inspection)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &inspection, 1 << 30)
        .await
        .unwrap();
    let old_tip = source.committed().index;
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&target).unwrap()
    );
    let stage = StagedLegacy::prepare(source, &uri, 1 << 20).await.unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(data.path().join(format!("agentd/.native-node-{previous}")))
        .unwrap();
    drop(stage);
    crate::cli::run_from(
        StandardHost::new(),
        [
            "agentd",
            "preserve-stock-preparation",
            "--data-root",
            data.path().to_str().unwrap(),
            "--operation",
            &previous.to_string(),
        ],
    )
    .await
    .unwrap();
    let preserved = data.path().join(format!(
        "store/shards/.native-preparations/{previous}/target"
    ));
    assert!(preserved.exists());
    assert!(!target.exists());
    let node = Node::start(cfg, Arc::new(StandardHost::new()))
        .await
        .unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "legacy after preservation")
        .await
        .unwrap();
    let fresh = serde_json::json!({"fixture":"definition after preservation"});
    assert_eq!(
        node.shared.state.read().sessions[&session].placement,
        crate::state::Placement::Prepared
    );
    let mut admitted = 0;
    for (step, command) in [
        Command::Activate {
            session,
            generation: 1,
        },
        Command::Redefine {
            session,
            definition: fresh.clone(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let response = crate::api::router(node.clone())
            .oneshot(
                Request::post("/shard/propose")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&command).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let proposed = serde_json::from_slice::<crate::node::Proposed>(
            &axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        if step == 0 {
            assert!(
                matches!(proposed.response, crate::state::Response::Ok),
                "synthetic activation: {:?}",
                proposed.response
            );
        } else {
            assert!(
                matches!(proposed.response,crate::state::Response::Value {ref value} if *value == serde_json::json!({"next_turn":true})),
                "synthetic redefine: {:?}",
                proposed.response
            );
        }
        admitted = proposed.index;
    }
    assert_eq!(
        node.shared.state.read().sessions[&session].next_definition,
        Some(fresh.clone())
    );
    assert!(admitted > old_tip);
    node.checkpoint_legacy_migration().await.unwrap();
    drop(node);
    let next = uuid::Uuid::new_v4();
    let receipt = NativePrimary::migrate_stock(data.path(), next, 21600, 1 << 20, 1 << 30, false)
        .await
        .unwrap();
    assert!(receipt.last_index >= admitted);
    let next_root = data.path().join(format!("store/.native-v2-{next}"));
    let native = NativePrimary::open(&format!(
        "native-v2+{}?archive_every_secs=21600",
        url::Url::from_directory_path(&next_root).unwrap()
    ))
    .unwrap();
    let restored = native.inspect_prefix(0).await.unwrap();
    assert_eq!(
        restored.state.sessions[&session].next_definition,
        Some(fresh)
    );
    assert!(preserved.join(".native-preparation-pending").exists());
    assert!(
        !next_root
            .join(format!("shards/.native-preparations/{previous}"))
            .exists(),
        "preserved candidates must not recursively clone"
    );
}
