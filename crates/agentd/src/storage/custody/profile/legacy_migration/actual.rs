//! Explicit single-attempt migration of the already recovered private fixture.
//! No production transport, executor, background Node loop or live activation.
use super::*;
use crate::{
    StandardHost,
    node::NodeConfig,
    storage::custody::legacy_source::{StockQuiescence, actual_cold::*},
};
use std::{collections::HashMap, os::unix::fs::DirBuilderExt};

fn phase(name: &'static str, started: std::time::Instant) {
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-native-phase","phase":name,"elapsed_ms":started.elapsed().as_millis(),"production_io":0})
    );
}

/// Continue only the observed complete COW from this owned timed-out experiment.
/// This receipt is NOT a production resumable-migration/activation contract.
/// Every pin/index/manifest is revalidated by the ordinary durable importer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_owned_complete_cow_continues_import_and_native_writer_gate() {
    use sha2::{Digest, Sha256};
    let Some((root, cohort)) = fixture() else {
        return;
    };
    assert!(
        !root.join("actual-native-migration-completed.json").exists(),
        "completed gate must not be repeated"
    );
    let data = recovered_root(&root, &cohort);
    let attempt = private_json(&root.join("actual-native-migration-attempt.json"));
    let qualified = private_json(&root.join("actual-native-completed-cow-qualified.json"));
    assert_eq!(qualified["scope"], "owned-offline-completed-cow-only");
    assert_eq!(qualified["copy_complete_observed_before_import"], true);
    assert_eq!(qualified["production_io"], 0);
    assert_eq!(qualified["operation"], attempt["operation"]);
    assert_eq!(qualified["source_snapshot"], cohort["source_snapshot"]);
    assert_eq!(qualified["guard_stop_reason"], "wall_cap");
    let log = safe(
        std::fs::read(root.join("local-checks/native-actual-native-conversion.log")),
        "owned COW guard log",
    );
    assert_eq!(
        hex::encode(Sha256::digest(log)),
        qualified["guard_log_sha256"].as_str().unwrap()
    );
    let operation: uuid::Uuid = safe(
        serde_json::from_value(attempt["operation"].clone()),
        "owned COW operation",
    );
    let target = data.join(format!("store/.native-v2-{operation}"));
    let stamp = safe(std::fs::symlink_metadata(&target), "owned native root");
    assert!(stamp.is_dir() && !stamp.file_type().is_symlink());
    assert_eq!(stamp.dev(), qualified["root_device"].as_u64().unwrap());
    assert_eq!(stamp.ino(), qualified["root_inode"].as_u64().unwrap());
    assert!(!data.join("store/.native-profile-v1.json").exists());
    let pending_path = target.join(".native-preparation-pending");
    let pending = safe(
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&pending_path),
        "owned pending marker",
    );
    assert_eq!(
        safe(std::fs::read(&pending_path), "owned pending contents"),
        b"legacy-migration-v1\n"
    );
    let started = std::time::Instant::now();
    let inspection = data.join(format!("native-source-resumed-{operation}"));
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&inspection),
        "owned resumed inspection",
    );
    let source = safe(
        LegacySource::inspect(&data, &inspection, 2 << 30).await,
        "owned resumed source",
    );
    let legacy = private_json(&root.join("recovered-legacy-writer-completed.json"));
    assert_eq!(
        source.committed().index,
        legacy["final_committed_index"].as_u64().unwrap()
    );
    safe(
        source.verify_archived_boundary().await,
        "owned resumed archive boundary",
    );
    let lease = source.clone_quiescence();
    let incarnation = source.state().state.incarnation;
    let protocol = source.state().state.active_protocol_version();
    assert_eq!(incarnation, attempt["incarnation"].as_u64().unwrap());
    assert_eq!(u64::from(protocol), attempt["protocol"].as_u64().unwrap());
    let members = source.members().clone();
    let mut digests = HashMap::new();
    for (id, session) in &source.state().state.sessions {
        digests.insert(*id, session_digest(session));
    }
    let catalog = safe(
        Catalog::open(&target.join(".custody")),
        "owned unregistered catalogue",
    )
    .scoped(0, incarnation);
    safe(catalog.require_profile(2), "owned unregistered profile");
    safe(
        catalog.require_import_target(),
        "owned candidate cannot have a writer",
    );
    safe(
        catalog.import_legacy_reservations(&source),
        "owned resumed reservation witness",
    );
    let raw = safe(Store::native_local(&target), "owned native raw root");
    phase("resumed_complete_cow_revalidated", started);
    let imported = safe(
        migration_metadata::import(&catalog, &raw).await,
        "owned resumed metadata import",
    );
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-native-import-completed","pins":imported.pins,"indexes":imported.indexes,"manifests":imported.manifests,"metadata_bytes":imported.metadata_bytes,"production_io":0,"elapsed_ms":started.elapsed().as_millis()})
    );
    let copy = safe(
        migration_stage::stage_initial_base(
            &catalog,
            &raw,
            &source.state().state,
            uuid::Uuid::new_v4(),
            1 << 30,
        )
        .await,
        "owned resumed native base",
    );
    phase("native_base_durable", started);
    let stage = StagedLegacy {
        source: source.into_proof(),
        primary: NativePrimary {
            raw,
            catalog,
            cadence: Default::default(),
            writer_version: 2,
        },
        copy,
        pending,
        pending_path,
    };
    seed_and_verify(
        stage,
        Case {
            root,
            data,
            cohort,
            operation,
            started,
            lease,
            incarnation,
            protocol,
            members,
            digests,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_recovered_writer_migrates_and_restarts_native() {
    let Some((root, cohort)) = fixture() else {
        return;
    };
    let data = recovered_root(&root, &cohort);
    let legacy = private_json(&root.join("recovered-legacy-writer-completed.json"));
    assert_eq!(legacy["source_snapshot"], cohort["source_snapshot"]);
    assert_eq!(legacy["complete"], true);
    let attempt = root.join("actual-native-migration-attempt.json");
    assert!(
        !attempt.exists(),
        "inspect an interrupted migration; never retry blindly"
    );
    assert!(!data.join("store/.native-profile-v1.json").exists());
    for entry in safe(
        std::fs::read_dir(data.join("store")),
        "offline migration preflight",
    ) {
        let entry = safe(entry, "offline migration entry");
        assert!(
            !entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b".native-v2-"),
            "prior native candidate requires explicit recovery"
        );
    }
    let started = std::time::Instant::now();
    let operation = uuid::Uuid::new_v4();
    let inspection = data.join(format!("native-source-{operation}"));
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&inspection),
        "offline native inspection",
    );
    let source = safe(
        LegacySource::inspect(&data, &inspection, 2 << 30).await,
        "offline native source",
    );
    assert_eq!(
        source.committed().index,
        legacy["final_committed_index"].as_u64().unwrap()
    );
    let lease = source.clone_quiescence();
    let incarnation = source.state().state.incarnation;
    let protocol = source.state().state.active_protocol_version();
    let members = source.members().clone();
    let mut digests = HashMap::new();
    for (id, session) in &source.state().state.sessions {
        digests.insert(*id, session_digest(session));
    }
    let target = data.join(format!("store/.native-v2-{operation}"));
    let uri = format!(
        "native-v2+{}",
        safe(url::Url::from_directory_path(&target), "offline native URI")
    );
    save(
        &attempt,
        &serde_json::json!({"version":1,"scope":"owned-offline-native-migration-only","source_snapshot":cohort["source_snapshot"],"operation":operation,"incarnation":incarnation,"protocol":protocol,"sessions":digests.len(),"production_io":0}),
    );
    phase("source_inspected", started);
    let stage = safe(
        StagedLegacy::prepare(source, &uri, 1 << 30).await,
        "offline native preparation",
    );
    phase("native_base_durable", started);
    seed_and_verify(
        stage,
        Case {
            root,
            data,
            cohort,
            operation,
            started,
            lease,
            incarnation,
            protocol,
            members,
            digests,
        },
    )
    .await;
}

struct Case {
    root: PathBuf,
    data: PathBuf,
    cohort: serde_json::Value,
    operation: uuid::Uuid,
    started: std::time::Instant,
    lease: StockQuiescence,
    incarnation: u64,
    protocol: u32,
    members: BTreeMap<u64, String>,
    digests: HashMap<everruns_contracts::typed_id::SessionId, [u8; 32]>,
}
async fn seed_and_verify(stage: StagedLegacy, case: Case) {
    let Case {
        root,
        data,
        cohort,
        operation,
        started,
        lease,
        incarnation,
        protocol,
        members,
        digests,
    } = case;
    let selected_uri = format!("native-v2+file:///data/store/.native-v2-{operation}");
    let cache = data.join(format!("agentd/.native-node-{operation}"));
    safe(
        std::fs::DirBuilder::new().mode(0o700).create(&cache),
        "offline native seed directory",
    );
    let seeded = safe(stage.seed(&cache).await, "offline native seed");
    safe(
        seeded.map_cache(&data, operation, false),
        "offline native cache map",
    );
    let primary = safe(
        seeded.finish_stock(&data, operation, &selected_uri),
        "offline native stock profile",
    );
    safe(lease.check(), "offline continuous writer exclusion");
    phase("native_profile_published", started);
    let cfg = NodeConfig {
        shard: 0,
        node_id: 1,
        members,
        data_dir: data.join("agentd/node"),
        store: safe(primary.view(), "offline native managed view"),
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
    let mut first = None;
    let mut last = 0;
    for pass in 0..2 {
        let node = safe(
            crate::node::Node::start(cfg.clone(), Arc::new(StandardHost::new())).await,
            "offline native node",
        );
        safe(
            node.raft
                .wait(Some(std::time::Duration::from_secs(10)))
                .current_leader(1, "offline migrated native writer")
                .await,
            "offline native leader",
        );
        {
            let state = node.shared.state.read();
            assert_eq!(state.incarnation, incarnation);
            assert_eq!(state.active_protocol_version(), protocol);
            assert_eq!(state.sessions.len(), digests.len());
            for (id, expected) in &digests {
                assert!(
                    *expected
                        == session_digest(state.sessions.get(id).expect("native session missing")),
                    "native serialized session fields changed"
                );
            }
        }
        let index = propose(node.clone()).await;
        if let Some(previous) = first {
            assert!(index > previous);
        } else {
            first = Some(index);
        }
        safe(
            node.shipper
                .flush(index, incarnation, || *node.shared.applied.borrow())
                .await,
            "offline native shipment",
        );
        safe(node.raft.shutdown().await, "offline native shutdown");
        drop(node);
        last = index;
        phase(
            if pass == 0 {
                "first_native_write_shipped"
            } else {
                "second_native_write_shipped_after_restart"
            },
            started,
        );
    }
    let prefix = safe(
        primary.inspect_prefix(0).await,
        "offline native archive-only prefix",
    );
    assert!(prefix.state.last_applied.unwrap().index >= last);
    assert_eq!(prefix.state.sessions.len(), digests.len());
    assert_eq!(prefix.state.incarnation, incarnation);
    assert_eq!(prefix.state.active_protocol_version(), protocol);
    for (id, expected) in &digests {
        assert!(
            *expected
                == session_digest(
                    prefix
                        .state
                        .sessions
                        .get(id)
                        .expect("native archive session missing")
                ),
            "native archive-only session fields changed"
        );
    }
    drop(prefix);
    safe(lease.check(), "offline native final writer exclusion");
    let record = serde_json::json!({"version":1,"scope":"owned-offline-native-migration-only","source_snapshot":cohort["source_snapshot"],"operation":operation,"sessions":digests.len(),"incarnation":incarnation,"protocol":protocol,"first_native_admitted_index":first,"last_native_admitted_index":last,"all_serialized_session_fields_preserved":true,"restart_and_archive_only_prefix_verified":true,"legacy_original_and_cache_preserved":true,"historical_pitr_qualified":false,"production_io":0,"executors_started":false,"background_node_loops_started":false,"elapsed_ms":started.elapsed().as_millis(),"complete":true});
    save(
        &root.join("actual-native-migration-completed.json"),
        &record,
    );
    // Private operation/indices stay in the local receipt, never stdout.
    println!(
        "{}",
        serde_json::json!({"kind":"offline-actual-native-migration-complete","sessions":digests.len(),"incarnation":incarnation,"protocol":protocol,"all_serialized_session_fields_preserved":true,"restart_and_archive_only_prefix_verified":true,"historical_pitr_qualified":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis()})
    );
}
