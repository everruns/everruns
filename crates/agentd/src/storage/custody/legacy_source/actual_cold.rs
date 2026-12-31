//! Explicit offline gates using an already restored immutable cohort. Never a
//! production command, transport fetch, executor, or substitute for full-host
//! schema/profile recovery. Ordinary test runs have no fixture and do no I/O.
use super::*;
use crate::{
    StandardHost,
    node::{Node, NodeConfig},
};
use axum::{body::Body, http::Request};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
};
use tower::ServiceExt;

pub(in crate::storage::custody) fn safe<T, E>(value: Result<T, E>, label: &str) -> T {
    value.unwrap_or_else(|_| panic!("{label}; private input details suppressed"))
}
pub(in crate::storage::custody) fn private_json(path: &Path) -> serde_json::Value {
    let mut file = safe(
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path),
        "offline receipt open",
    );
    let m = safe(file.metadata(), "offline receipt metadata");
    assert!(m.is_file() && m.mode() & 0o077 == 0 && m.len() <= 16 << 10);
    let mut bytes = Vec::new();
    safe(
        Read::by_ref(&mut file)
            .take((16 << 10) + 1)
            .read_to_end(&mut bytes),
        "offline receipt read",
    );
    assert!(bytes.len() <= 16 << 10);
    safe(serde_json::from_slice(&bytes), "offline receipt decode")
}
pub(in crate::storage::custody) fn save(path: &Path, value: &serde_json::Value) {
    let mut file = safe(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path),
        "offline receipt create-only",
    );
    safe(
        serde_json::to_writer(&mut file, value),
        "offline receipt encode",
    );
    safe(file.flush(), "offline receipt flush");
    safe(file.sync_all(), "offline receipt sync");
    safe(
        File::open(path.parent().unwrap()).and_then(|f| f.sync_all()),
        "offline receipt parent sync",
    );
}
pub(in crate::storage::custody) fn fixture() -> Option<(PathBuf, serde_json::Value)> {
    let root = std::env::var_os("EVERRUNS_OFFLINE_RECOVERED_WRITER_ROOT")?;
    let root = safe(PathBuf::from(root).canonicalize(), "offline root");
    let m = safe(root.metadata(), "offline root metadata");
    assert!(m.is_dir() && m.mode() & 0o077 == 0);
    let receipt = private_json(&root.join("current-primary-exact-view-receipt.json"));
    assert_eq!(receipt["complete"], true);
    assert_eq!(receipt["production_io"], 0);
    Some((root, receipt))
}

#[test]
fn offline_actual_cold_writer_prepares_a_private_complete_cow_store() {
    let Some((root, source)) = fixture() else {
        return;
    };
    let receipt_path = root.join("recovered-legacy-writer-source.json");
    assert!(
        !receipt_path.exists(),
        "do not duplicate an already completed offline copy"
    );
    let data = safe(
        tempfile::Builder::new()
            .prefix("recovered-legacy-writer-working-")
            .tempdir_in(&root),
        "offline working directory",
    )
    .keep();
    safe(
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)),
        "offline directory mode",
    );
    let store = data.join("store");
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&store),
        "offline working store",
    );
    let started = std::time::Instant::now();
    let copied = safe(
        super::super::migration_clone::cow_tree_into(
            &root.join("legacy-current-exact-view"),
            &store,
            &[],
            200_000,
            200 << 30,
        ),
        "offline whole-store COW",
    );
    let data_meta = safe(data.metadata(), "offline data identity");
    let store_meta = safe(store.metadata(), "offline store identity");
    save(
        &receipt_path,
        &serde_json::json!({
            "version":1,"scope":"owned-offline-recovered-writer-only",
            "source_snapshot":source["source_snapshot"],
            "data_leaf":data.file_name().unwrap().to_str().unwrap(),
            "data_device":data_meta.dev(),"data_inode":data_meta.ino(),
            "store_device":store_meta.dev(),"store_inode":store_meta.ino(),
            "files":copied.files,"directories":copied.directories,"logical_bytes":copied.logical_bytes,
            "complete":true,"production_io":0,"payload_bytes_copied_by_userspace":0,
            "elapsed_ms":started.elapsed().as_millis()
        }),
    );
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-cold-writer-cow","files":copied.files,"directories":copied.directories,"logical_bytes":copied.logical_bytes,"elapsed_ms":started.elapsed().as_millis(),"production_io":0,"writers_started":false})
    );
}

pub(in crate::storage::custody) fn recovered_root(
    root: &Path,
    source: &serde_json::Value,
) -> PathBuf {
    let receipt = private_json(&root.join("recovered-legacy-writer-source.json"));
    assert_eq!(receipt["version"], 1);
    assert_eq!(receipt["scope"], "owned-offline-recovered-writer-only");
    assert_eq!(receipt["source_snapshot"], source["source_snapshot"]);
    assert_eq!(receipt["complete"], true);
    assert_eq!(receipt["production_io"], 0);
    let leaf = receipt["data_leaf"].as_str().unwrap();
    assert!(leaf.starts_with("recovered-legacy-writer-working-") && !leaf.contains('/'));
    let data = root.join(leaf);
    for (path, device, inode) in [
        (&data, "data_device", "data_inode"),
        (&data.join("store"), "store_device", "store_inode"),
    ] {
        let m = safe(std::fs::symlink_metadata(path), "offline working identity");
        assert!(m.is_dir() && !m.file_type().is_symlink() && m.mode() & 0o077 == 0);
        assert_eq!(m.dev(), receipt[device].as_u64().unwrap());
        assert_eq!(m.ino(), receipt[inode].as_u64().unwrap());
    }
    data
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_cold_copy_rebuilds_and_restarts_a_writer_without_original_cache() {
    let Some((root, source)) = fixture() else {
        return;
    };
    let data = recovered_root(&root, &source);
    let receipt_path = root.join("recovered-legacy-writer-completed.json");
    assert!(
        !receipt_path.exists(),
        "do not repeat an already completed recovery"
    );
    let agentd = data.join("agentd");
    assert!(
        !agentd.exists(),
        "a partial recovery needs explicit diagnosis, never blind retry"
    );
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&agentd),
        "offline agentd directory",
    );
    safe(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(data.join("everruns.lock")),
        "offline process lease",
    );
    let owner = safe(
        StockQuiescence::acquire(&data),
        "offline stopped-host lease",
    );
    let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: BTreeMap::from([(0, members.clone())]),
    };
    save(
        &agentd.join("topology.json"),
        &safe(serde_json::to_value(&topology), "offline topology encode"),
    );
    let store = safe(
        Store::open(
            safe(
                url::Url::from_directory_path(data.join("store")),
                "offline primary URI",
            )
            .as_str(),
        ),
        "offline primary",
    );
    let local = agentd.join("node");
    let started = std::time::Instant::now();
    let rebuilt = safe(
        crate::restore::rebuild(
            &store,
            0,
            &members,
            &BTreeMap::from([(1, local.clone())]),
            None,
            None,
        )
        .await,
        "offline actual-data rebuild",
    );
    assert_eq!(rebuilt.from_survivor, 0);
    let cfg = NodeConfig {
        shard: 0,
        node_id: 1,
        members,
        data_dir: local.clone(),
        store: store.clone(),
        memory_budget: 4 << 30,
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
    };
    let node = safe(
        Node::start(cfg.clone(), Arc::new(StandardHost::new())).await,
        "offline actual-data node start",
    );
    safe(node.bootstrap().await, "offline recovered node bootstrap");
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .current_leader(1, "offline recovered writer")
            .await,
        "offline leader",
    );
    assert_eq!(node.shared.state.read().sessions.len(), rebuilt.sessions);
    assert_eq!(node.shared.state.read().incarnation, rebuilt.incarnation);
    let protocol = node.shared.state.read().active_protocol_version();
    let first = propose(node.clone()).await;
    safe(
        node.checkpoint_legacy_migration().await,
        "offline first writer checkpoint",
    );
    drop(node);
    let node = safe(
        Node::start(cfg, Arc::new(StandardHost::new())).await,
        "offline actual-data restart",
    );
    safe(node.bootstrap().await, "offline restarted bootstrap");
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .current_leader(1, "offline writer restart")
            .await,
        "offline restarted leader",
    );
    assert_eq!(node.shared.state.read().sessions.len(), rebuilt.sessions);
    assert_eq!(node.shared.state.read().incarnation, rebuilt.incarnation);
    assert_eq!(node.shared.state.read().active_protocol_version(), protocol);
    let second = propose(node.clone()).await;
    assert!(second > first);
    safe(
        node.checkpoint_legacy_migration().await,
        "offline restarted writer checkpoint",
    );
    drop(node);
    safe(owner.check(), "offline host exclusion still held");
    drop(owner);
    let inspection = data.join("recovered-source-inspection");
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&inspection),
        "offline recovered inspection directory",
    );
    let inspected = safe(
        LegacySource::inspect(&data, &inspection, 2 << 30).await,
        "offline recovered source verification",
    );
    safe(
        inspected.verify_archived_boundary().await,
        "offline recovered archive-only boundary",
    );
    assert_eq!(inspected.state().state.sessions.len(), rebuilt.sessions);
    assert_eq!(inspected.state().state.active_protocol_version(), protocol);
    save(
        &receipt_path,
        &serde_json::json!({"version":1,"scope":"owned-offline-recovered-writer-only","source_snapshot":source["source_snapshot"],"sessions":rebuilt.sessions,"incarnation":rebuilt.incarnation,"protocol":protocol,"first_admitted_index":first,"second_admitted_index":second,"final_committed_index":inspected.committed().index,"original_cache_used":false,"independent_original_final_tip_witness":false,"executors_started":false,"background_node_loops_started":false,"control_plane_configured":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis(),"complete":true}),
    );
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-recovered-legacy-writer","sessions":rebuilt.sessions,"incarnation":rebuilt.incarnation,"protocol":protocol,"original_cache_used":false,"two_http_admissions_across_restart":true,"archive_only_boundary_verified":true,"independent_original_final_tip_witness":false,"executors_started":false,"background_node_loops_started":false,"control_plane_configured":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis()})
    );
}

pub(in crate::storage::custody) async fn propose(node: Arc<Node>) -> u64 {
    let response = safe(
        crate::api::router(node)
            .oneshot(
                Request::post("/shard/propose")
                    .header("content-type", "application/json")
                    .body(Body::from(safe(
                        serde_json::to_vec(&crate::state::Command::Batch {
                            commands: Vec::new(),
                        }),
                        "offline empty batch encode",
                    )))
                    .unwrap(),
            )
            .await,
        "offline proposal",
    );
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = safe(
        axum::body::to_bytes(response.into_body(), 4096).await,
        "offline proposal response",
    );
    safe(
        serde_json::from_slice::<crate::node::Proposed>(&bytes),
        "offline proposal receipt",
    )
    .index
}

/// Diagnosis on the existing owned failed fixture; never allocate another
/// incarnation or use this as production resume/activation authority.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_failed_checkpoint_classifies_existing_cache_without_rebuild() {
    let Some((root, source)) = fixture() else {
        return;
    };
    let data = recovered_root(&root, &source);
    assert!(!root.join("recovered-legacy-writer-completed.json").exists());
    let owner = safe(
        StockQuiescence::acquire(&data),
        "offline diagnostic exclusion",
    );
    let store = safe(
        Store::open(
            safe(
                url::Url::from_directory_path(data.join("store")),
                "offline diagnostic URI",
            )
            .as_str(),
        ),
        "offline diagnostic store",
    );
    let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
    let node = safe(
        Node::start(
            NodeConfig {
                shard: 0,
                node_id: 1,
                members,
                data_dir: data.join("agentd/node"),
                store,
                memory_budget: 4 << 30,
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
        .await,
        "offline diagnostic existing-cache start",
    );
    safe(node.bootstrap().await, "offline diagnostic bootstrap");
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .current_leader(1, "offline diagnostic leader")
            .await,
        "offline diagnostic leader",
    );
    let result = node.checkpoint_legacy_migration().await;
    let class = match &result {
        Ok(()) => "checkpoint_succeeded",
        Err(error) => {
            let text = error
                .chain()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains("no archived snapshot covers") {
                "archive_log_gap"
            } else if text.contains("prefix before") && text.contains("no archived snapshot") {
                "archive_prefix_gap"
            } else if text.contains("exceeds 1GiB body bound") {
                "body_bound"
            } else if text.contains("final WAL shipment timed out") {
                "final_wal_timeout"
            } else if text.contains("barrier timed out") {
                "barrier_timeout"
            } else if text.contains("unapplied or uncommitted WAL tail") {
                "uncommitted_tail"
            } else if text.contains("checkpoint needs 3GiB reserve") {
                "scratch_reserve"
            } else {
                "unclassified_private_error"
            }
        }
    };
    println!(
        "{}",
        serde_json::json!({"kind":"offline-existing-cache-checkpoint-diagnosis","class":class,"original_cache_used":false,"rebuild_repeated":false,"production_io":0,"executors_started":false})
    );
    // Preserve the fixed classification only, never the underlying error/body.
    save(
        &root.join("recovered-writer-checkpoint-failure.json"),
        &serde_json::json!({"version":1,"scope":"owned-offline-recovered-writer-only","class":class,"source_snapshot":source["source_snapshot"],"production_io":0,"rebuild_repeated":false}),
    );
    let _ = node.raft.shutdown().await;
    drop(node);
    safe(owner.check(), "offline diagnostic owner");
    assert_ne!(
        class, "unclassified_private_error",
        "inspect error classes privately before retrying"
    );
}

fn checkpoint_class(error: &anyhow::Error) -> &'static str {
    let text = error
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    if text.contains("no archived snapshot covers") {
        "archive_log_gap"
    } else if text.contains("prefix before") && text.contains("no archived snapshot") {
        "archive_prefix_gap"
    } else if text.contains("exceeds 1GiB body bound") {
        "body_bound"
    } else if text.contains("final WAL shipment timed out") {
        "final_wal_timeout"
    } else if text.contains("barrier timed out") {
        "barrier_timeout"
    } else if text.contains("unapplied or uncommitted WAL tail") {
        "uncommitted_tail"
    } else if text.contains("checkpoint needs 3GiB reserve") {
        "scratch_reserve"
    } else {
        "unclassified_private_error"
    }
}
async fn checkpoint(node: &Arc<Node>, phase: &'static str) {
    if let Err(error) = node.checkpoint_legacy_migration().await {
        println!(
            "{}",
            serde_json::json!({"kind":"offline-owned-writer-checkpoint-failure","phase":phase,"class":checkpoint_class(&error),"production_io":0})
        );
        panic!("offline recovered checkpoint failed; input details suppressed");
    }
}
pub(in crate::storage::custody) fn session_digest(
    session: &crate::state::SessionState,
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(b.len() as u64)
                .filter(|v| *v <= 64 << 20)
                .ok_or_else(|| std::io::Error::other("bounded session comparison exceeds 64MiB"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    safe(
        serde_json::to_writer(&mut Count(0), session),
        "offline per-session comparison bound",
    );
    let mut value = safe(serde_json::to_value(session), "offline session projection");
    fn canonical(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.sort_keys();
                for item in map.values_mut() {
                    canonical(item);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    canonical(item);
                }
            }
            _ => {}
        }
    }
    canonical(&mut value);
    if let Some(serde_json::Value::Array(set)) = value
        .get_mut("authority")
        .and_then(|v| v.get_mut("finalizing"))
    {
        set.sort_by_key(|v| v.to_string());
    }
    struct Hash(Sha256);
    impl Write for Hash {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.update(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Hash(Sha256::new());
    safe(
        serde_json::to_writer(&mut hash, &value),
        "offline canonical session digest",
    );
    hash.0.finalize().into()
}

/// Continue only the diagnosed private fixture. No second rebuild, native
/// adoption, copied-domain authority or production recovery permission.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_owned_writer_continues_after_verified_shipping_fix() {
    let Some((root, source)) = fixture() else {
        return;
    };
    let data = recovered_root(&root, &source);
    let diagnosis = private_json(&root.join("recovered-writer-checkpoint-failure.json"));
    assert_eq!(diagnosis["scope"], "owned-offline-recovered-writer-only");
    assert_eq!(diagnosis["source_snapshot"], source["source_snapshot"]);
    assert_eq!(diagnosis["class"], "archive_log_gap");
    assert_eq!(diagnosis["rebuild_repeated"], false);
    let receipt_path = root.join("recovered-legacy-writer-completed.json");
    assert!(!receipt_path.exists(), "do not repeat completed recovery");
    assert!(
        !data.join("store/.custody").exists(),
        "not a native/copy-domain rebind"
    );
    let owner = safe(
        StockQuiescence::acquire(&data),
        "offline continued writer exclusion",
    );
    let origin = safe(
        Store::open(
            safe(
                url::Url::from_directory_path(root.join("legacy-current-exact-view")),
                "offline immutable donor URI",
            )
            .as_str(),
        ),
        "offline immutable donor",
    );
    let mut expected = safe(
        crate::restore::state_at(&origin, 0, None).await,
        "offline donor comparison state",
    );
    let source_incarnation = expected.state.incarnation;
    let sessions = expected.state.sessions.len();
    let protocol = expected.state.active_protocol_version();
    let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: BTreeMap::from([(0, members.clone())]),
    };
    assert!(
        private_json(&data.join("agentd/topology.json"))
            == safe(
                serde_json::to_value(topology),
                "offline topology comparison"
            )
    );
    let store = safe(
        Store::open(
            safe(
                url::Url::from_directory_path(data.join("store")),
                "offline continued URI",
            )
            .as_str(),
        ),
        "offline continued store",
    );
    let cfg = NodeConfig {
        shard: 0,
        node_id: 1,
        members,
        data_dir: data.join("agentd/node"),
        store,
        memory_budget: 4 << 30,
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
    };
    let started = std::time::Instant::now();
    let node = safe(
        Node::start(cfg.clone(), Arc::new(StandardHost::new())).await,
        "offline continued existing-cache node",
    );
    safe(node.bootstrap().await, "offline continued bootstrap");
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .current_leader(1, "offline continued writer")
            .await,
        "offline continued leader",
    );
    let incarnation = node.shared.state.read().incarnation;
    assert!(incarnation > source_incarnation);
    assert_eq!(node.shared.state.read().active_protocol_version(), protocol);
    let branch = node
        .shared
        .state
        .read()
        .sessions
        .values()
        .next()
        .expect("representative donor is populated")
        .branch;
    assert!(expected.state.sessions.values().all(|s| s.branch != branch));
    crate::restore::renew_with_branch(&mut expected.state, incarnation, branch);
    let mut digests = std::collections::HashMap::new();
    {
        let actual = node.shared.state.read();
        assert_eq!(actual.sessions.len(), sessions);
        assert!(actual.sessions.values().all(|s| s.branch == branch));
        for (id, session) in &expected.state.sessions {
            let digest = session_digest(session);
            let restored = actual.sessions.get(id).expect("restored session missing");
            assert!(
                digest == session_digest(restored),
                "restored serialized session fields differ from expected renewal"
            );
            digests.insert(*id, digest);
        }
    }
    drop(expected); // Keep only bounded digests, never another complete JSON body.
    let first = propose(node.clone()).await;
    checkpoint(&node, "continued_first").await;
    drop(node);
    let node = safe(
        Node::start(cfg, Arc::new(StandardHost::new())).await,
        "offline continued restart",
    );
    safe(
        node.bootstrap().await,
        "offline continued restart bootstrap",
    );
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .current_leader(1, "offline continued restart")
            .await,
        "offline continued restart leader",
    );
    safe(
        node.raft
            .wait(Some(std::time::Duration::from_secs(10)))
            .applied_index_at_least(Some(first), "offline acknowledged prefix restored")
            .await,
        "offline replayed admission",
    );
    {
        let actual = node.shared.state.read();
        assert_eq!(actual.incarnation, incarnation);
        assert_eq!(actual.active_protocol_version(), protocol);
        assert_eq!(actual.sessions.len(), digests.len());
        for (id, digest) in &digests {
            assert!(
                *digest
                    == session_digest(actual.sessions.get(id).expect("restarted session missing")),
                "restarted serialized session fields differ"
            );
        }
    }
    let second = propose(node.clone()).await;
    assert!(second > first);
    checkpoint(&node, "continued_second").await;
    drop(node);
    safe(owner.check(), "offline continued owner");
    drop(owner);
    let inspection = data.join("continued-source-inspection");
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&inspection),
        "offline continued inspection",
    );
    let inspected = safe(
        LegacySource::inspect(&data, &inspection, 2 << 30).await,
        "offline continued independent source",
    );
    safe(
        inspected.verify_archived_boundary().await,
        "offline continued archived boundary",
    );
    assert_eq!(inspected.state().state.sessions.len(), sessions);
    let report = serde_json::json!({"version":1,"scope":"owned-offline-recovered-writer-only","source_snapshot":source["source_snapshot"],"sessions":sessions,"incarnation":incarnation,"protocol":protocol,"first_admitted_index":first,"second_admitted_index":second,"final_committed_index":inspected.committed().index,"all_serialized_session_fields_compared_after_expected_renewal":true,"same_session_digests_after_restart":true,"original_cache_used":false,"rebuild_repeated":false,"independent_original_final_tip_witness":false,"executors_started":false,"background_node_loops_started":false,"control_plane_configured":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis(),"complete":true});
    save(&receipt_path, &report);
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-recovered-writer-complete","sessions":sessions,"incarnation":incarnation,"protocol":protocol,"all_serialized_session_fields_compared_after_expected_renewal":true,"same_session_digests_after_restart":true,"two_http_admissions_across_restart":true,"archived_boundary_verified":true,"original_cache_used":false,"rebuild_repeated":false,"independent_original_final_tip_witness":false,"executors_started":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis()})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_completed_writer_reopens_with_original_cache_bound() {
    let Some((root, source)) = fixture() else {
        return;
    };
    let data = recovered_root(&root, &source);
    let completed = private_json(&root.join("recovered-legacy-writer-completed.json"));
    assert_eq!(completed["scope"], "owned-offline-recovered-writer-only");
    assert_eq!(completed["source_snapshot"], source["source_snapshot"]);
    assert_eq!(completed["complete"], true);
    let inspection = safe(
        tempfile::Builder::new()
            .prefix("completed-writer-bound-")
            .tempdir_in(&root),
        "offline completed inspection",
    );
    safe(
        std::fs::set_permissions(inspection.path(), std::fs::Permissions::from_mode(0o700)),
        "offline completed inspection mode",
    );
    let inspected = safe(
        LegacySource::inspect(&data, inspection.path(), 2 << 30).await,
        "offline original 2GiB logical cache bound",
    );
    safe(
        inspected.verify_archived_boundary().await,
        "offline completed archive-only boundary",
    );
    assert_eq!(
        inspected.committed().index,
        completed["final_committed_index"].as_u64().unwrap()
    );
    assert_eq!(
        inspected.state().state.sessions.len() as u64,
        completed["sessions"].as_u64().unwrap()
    );
    assert_eq!(
        inspected.state().state.active_protocol_version() as u64,
        completed["protocol"].as_u64().unwrap()
    );
    let report = serde_json::json!({"kind":"offline-completed-writer-original-cache-bound","logical_cache_copy_cap_bytes":2u64<<30,"committed_boundary_unchanged":true,"archived_boundary_verified":true,"no_new_admission":true,"production_io":0});
    save(&root.join("recovered-source-original-bound.json"), &report);
    println!("{report}");
}
