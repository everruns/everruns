//! Managed host publication from an immutable captured native donor. No old
//! local checkpoint/WAL, catalogue lock files or cache inode is reused.
use super::*;
use crate::storage::custody::{backup_read::NativeBackupReader, legacy_source::StockQuiescence};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copied_host_recovery_publishes_only_verified_seed_and_resumes_interrupted_profile() {
    let parent = private_dir();
    let operation = uuid::Uuid::new_v4();
    let leaf = format!(".native-v2-{operation}");
    let source_root = parent.path().join("source");
    let source_uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&source_root).unwrap()
    );
    let source = NativePrimary::initialize_empty(&source_uri).unwrap();
    let local = private_dir();
    let node = source
        .start_node(
            config(local.path(), source.view().unwrap(), 1),
            Arc::new(crate::StandardHost::new()),
            Default::default(),
        )
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "host recovery source leader")
        .await
        .unwrap();
    let through = propose(node.clone(), 99).await;
    node.shipper
        .flush(through, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !node
            .shared
            .custody_checkpoints
            .get()
            .unwrap()
            .covered(through)
            .await
            .unwrap()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let capture = private_dir();
    let backup = source
        .capture_backup(capture.path(), 4 << 20)
        .await
        .unwrap();
    let logical = backup.receipt.logical_store.clone();
    let donor = private_dir();
    super::cold::copy_tree(&source_root, donor.path(), &mut (512, 8 << 20));
    let captured = donor.path().join(".custody/backup-current");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&captured)
        .unwrap();
    super::cold::copy_tree(capture.path(), &captured, &mut (32, 4 << 20));
    let old_cache = std::fs::symlink_metadata(local.path()).unwrap();
    drop(backup);
    node.raft.shutdown().await.unwrap();
    drop(node);
    local.close().unwrap();
    let data = private_dir();
    for name in ["store", "agentd", "agentd/node"] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(data.path().join(name))
            .unwrap();
    }
    std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
    let root = data.path().join("store").join(&leaf);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    super::cold::copy_tree(donor.path(), &root, &mut (512, 8 << 20));
    let store_uri = format!("native-v2+file:///data/store/{leaf}");
    let old_profile=serde_json::to_vec(&serde_json::json!({"version":1,"operation":operation,"store_uri":store_uri,"logical_store":logical,"cache":{"dev":old_cache.dev(),"ino":old_cache.ino()}})).unwrap();
    let profile = data.path().join("store/.native-profile-v1.json");
    std::fs::write(&profile, &old_profile).unwrap();
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o600)).unwrap();
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: BTreeMap::from([(0, BTreeMap::from([(1, "127.0.0.1:1".into())]))]),
    };
    let topology_path = data.path().join("agentd/topology.json");
    std::fs::write(&topology_path, serde_json::to_vec(&topology).unwrap()).unwrap();
    std::fs::set_permissions(&topology_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let lease = StockQuiescence::acquire(data.path()).unwrap();
    let reader = NativeBackupReader::open(donor.path(), &captured).unwrap();
    let catalog = reader.stage_catalogue(&root).unwrap();
    let recovered = NativePrimary {
        raw: Store::native_local(&root).unwrap(),
        catalog,
        cadence: Default::default(),
        writer_version: 2,
    };
    let fresh = data.path().join("agentd/node");
    let active = recovered
        .pause(0)
        .await
        .unwrap()
        .prepare(&topology.shards[&0], 1 << 20)
        .await
        .unwrap()
        .seed(&BTreeMap::from([(1, fresh.clone())]))
        .await
        .unwrap()
        .activate()
        .await
        .unwrap();
    let handoff = active.handoff.clone();
    let primary = active.primary.clone();
    let attempt = || NativeActivation {
        primary: primary.clone(),
        handoff: handoff.clone(),
        verified_seeds: 1,
    };
    let original_topology = std::fs::read(&topology_path).unwrap();
    let mut wrong_topology = topology.clone();
    wrong_topology
        .shards
        .get_mut(&0)
        .unwrap()
        .insert(1, "127.0.0.1:2".into());
    std::fs::write(&topology_path, serde_json::to_vec(&wrong_topology).unwrap()).unwrap();
    assert!(
        attempt()
            .verify_stock_recovery(data.path(), lease.clone(), &store_uri, 1 << 20)
            .await
            .is_err(),
        "a different endpoint cannot replace sealed membership"
    );
    std::fs::write(&topology_path, &original_topology).unwrap();
    let pending = root.join(".native-preparation-pending");
    let original_pending = std::fs::read(&pending).unwrap();
    std::fs::write(&pending, b"foreign pending operation").unwrap();
    assert!(
        attempt()
            .verify_stock_recovery(data.path(), lease.clone(), &store_uri, 1 << 20)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&profile).unwrap(), old_profile);
    std::fs::write(&pending, &original_pending).unwrap();
    let bound = active
        .verify_stock_recovery(data.path(), lease.clone(), &store_uri, 1 << 20)
        .await
        .unwrap();
    assert!(bound.publish(true).is_err());
    assert_eq!(std::fs::read(&profile).unwrap(), old_profile);
    assert!(root.join(".native-preparation-pending").exists());
    assert!(
        Store::open(&format!(
            "native-v2+{}",
            url::Url::from_directory_path(&root).unwrap()
        ))
        .is_err()
    );
    let active = NativeActivation {
        primary: primary.clone(),
        handoff: handoff.clone(),
        verified_seeds: 1,
    };
    let bound = active
        .verify_stock_recovery(data.path(), lease.clone(), &store_uri, 1 << 20)
        .await
        .unwrap();
    let recovered = bound.publish(false).unwrap();
    assert!(!root.join(".native-preparation-pending").exists());
    if let Some(helper) = std::env::var_os("EVERRUNS_NATIVE_PROFILE_CONSUMER") {
        let output = std::process::Command::new("python3")
            .args(["-I", "-S"])
            .arg(helper)
            .arg("profile")
            .arg("--data-root")
            .arg(data.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "managed profile consumer refused the verified synthetic handoff"
        );
        assert!(output.stderr.is_empty());
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), store_uri);
    }

    assert!(captured.join("catalog.db").exists());
    let selected: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&profile).unwrap()).unwrap();
    assert_eq!(selected["version"], 2);
    assert_eq!(selected["recovery"]["owner"], handoff.owner.to_string());
    assert_ne!(selected["cache"]["ino"].as_u64().unwrap(), old_cache.ino());
    // A second readback is allowed only while the seed is still unstarted.
    let active = NativeActivation {
        primary: recovered.clone(),
        handoff: handoff.clone(),
        verified_seeds: 1,
    };
    active
        .verify_stock_recovery(data.path(), lease.clone(), &store_uri, 1 << 20)
        .await
        .unwrap()
        .publish(false)
        .unwrap();
    let resumed = recovered
        .start_node(
            config(&fresh, recovered.view().unwrap(), 1),
            Arc::new(crate::StandardHost::new()),
            Default::default(),
        )
        .await
        .unwrap();
    resumed
        .raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "recovered host leader")
        .await
        .unwrap();
    assert_eq!(resumed.shared.state.read().feed.acked, (99, 0));
    let through = propose(resumed.clone(), 123).await;
    resumed
        .shipper
        .flush(through, handoff.incarnation, || {
            *resumed.shared.applied.borrow()
        })
        .await
        .unwrap();
    assert_eq!(
        recovered.inspect_prefix(0).await.unwrap().state.feed.acked,
        (123, 0)
    );
    resumed.raft.shutdown().await.unwrap();
    drop(resumed);
    let active = NativeActivation {
        primary: recovered,
        handoff,
        verified_seeds: 1,
    };
    assert!(
        active
            .verify_stock_recovery(data.path(), lease, &store_uri, 1 << 20)
            .await
            .is_err(),
        "started WAL is not a fresh recovery handoff"
    );
}
