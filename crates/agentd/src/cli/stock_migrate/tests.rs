//! Real operator entrypoints: storage fixtures are consumed by the CLI layer.
use crate::state::Command;
use crate::storage::custody::historical_stock_fixture as fixture;
use crate::{NativeBackupReader, NativePrimary, StandardHost, node::Node};
use axum::{body::Body, http::Request};
use everruns_contracts::typed_id::SessionId;
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::Arc,
    time::Duration,
};
use tower::ServiceExt;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stock_cli_uses_the_real_quiesced_transfer_and_refuses_a_second_operation() {
    let (data, _, _, _, _, _, _) = fixture().await;
    let operation = uuid::Uuid::new_v4().to_string();
    let args = [
        "agentd",
        "migrate-stock",
        "--data-root",
        data.path().to_str().unwrap(),
        "--operation",
        &operation,
        "--archive-every-secs",
        "21600",
        "--max-body-bytes",
        "1048576",
        "--max-cache-bytes",
        "1073741824",
    ];
    crate::cli::run_from(crate::StandardHost::new(), args)
        .await
        .unwrap();
    assert!(data.path().join("store/.native-profile-v1.json").exists());
    assert!(
        data.path()
            .join(format!("agentd/legacy-node-{operation}"))
            .exists()
    );
    assert!(
        crate::cli::run_from(crate::StandardHost::new(), args)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stock_recovery_cli_restores_pre_ratchet_history_and_starts_a_new_writer() {
    let (data, mut cfg, session, needed, _, _, start) = fixture().await;
    let operation = uuid::Uuid::new_v4();
    NativePrimary::migrate_stock(data.path(), operation, 21600, 1 << 20, 1 << 30, false)
        .await
        .unwrap();
    let root = data.path().join(format!("store/.native-v2-{operation}"));
    let uri = format!(
        "native-v2+{}?archive_every_secs=21600",
        url::Url::from_directory_path(&root).unwrap()
    );
    let primary = NativePrimary::open(&uri).unwrap();
    let capture = tempfile::tempdir().unwrap();
    std::fs::set_permissions(capture.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let backup = primary
        .capture_backup(capture.path(), 32 << 20)
        .await
        .unwrap();
    let cold = tempfile::tempdir().unwrap();
    std::fs::set_permissions(cold.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["store", "agentd", "agentd/node"] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(cold.path().join(name))
            .unwrap();
    }
    std::fs::write(cold.path().join("everruns.lock"), b"").unwrap();
    for name in ["store/.native-profile-v1.json", "agentd/topology.json"] {
        std::fs::copy(data.path().join(name), cold.path().join(name)).unwrap();
    }
    let at = (start + 3 * 3_600_000).to_string();
    crate::cli::run_from(
        crate::StandardHost::new(),
        [
            "agentd",
            "recover-stock",
            "--data-root",
            cold.path().to_str().unwrap(),
            "--donor",
            root.to_str().unwrap(),
            "--capture",
            capture.path().to_str().unwrap(),
            "--expected-incarnation",
            "3",
            "--max-body-bytes",
            "1048576",
            "--at-ms",
            &at,
        ],
    )
    .await
    .unwrap();
    let recovered_root = cold.path().join(format!("store/.native-v2-{operation}"));
    let recovered = NativePrimary::open(&format!(
        "native-v2+{}?archive_every_secs=21600",
        url::Url::from_directory_path(&recovered_root).unwrap()
    ))
    .unwrap();
    let status = recovered.status(0).await.unwrap();
    assert_eq!(status.incarnation, 4);
    assert_eq!(
        status.last_handoff.as_ref().unwrap().selected_at_ms,
        Some(start + 3 * 3_600_000)
    );
    cfg.data_dir = cold.path().join("agentd/node");
    cfg.store = recovered.view().unwrap();
    let node = Node::start(cfg, Arc::new(StandardHost::new()))
        .await
        .unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "cold stock writer")
        .await
        .unwrap();
    {
        let state = node.shared.state.read();
        assert_eq!(state.active_protocol_version(), 6);
        assert_eq!(state.sessions[&session].segments, [needed]);
    }
    let response = crate::api::router(node.clone())
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&Command::Reserve {
                        session: SessionId::new(),
                        now_ms: 0,
                    })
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
        .flush(index, 4, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let again = tempfile::tempdir().unwrap();
    std::fs::set_permissions(again.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let new_backup = recovered
        .capture_backup(again.path(), 32 << 20)
        .await
        .unwrap();
    assert_eq!(
        NativeBackupReader::open(&recovered_root, again.path())
            .unwrap()
            .restore_prefix(0)
            .await
            .unwrap()
            .last,
        index
    );
    node.raft.shutdown().await.unwrap();
    drop(node);
    drop(new_backup);
    drop(backup);
    assert_eq!(primary.status(0).await.unwrap().incarnation, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preserved_unstarted_cli_preparation_cannot_hide_new_legacy_writes() {
    let (data, cfg, session, previous, old_tip) =
        crate::storage::custody::historical_unstarted_stock_fixture().await;
    let target = data.path().join(format!("store/.native-v2-{previous}"));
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
