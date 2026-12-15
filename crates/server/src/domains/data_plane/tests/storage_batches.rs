use super::*;
use crate::domains::data_plane::session_plane::SessionPlane;
use crate::domains::data_plane::storage_batches::StorageSeeder;
use everruns_contracts::session_commands::{STORAGE_BATCH_MAX_BYTES, STORAGE_BATCH_MAX_OPERATIONS};
use everruns_contracts::typed_id::SessionId;

fn batches(seen: &Stub) -> Vec<Value> {
    seen.lock()
        .commands
        .iter()
        .filter(|(_, command, _)| command == "storage-batch")
        .map(|(_, _, body)| body.clone())
        .collect()
}

#[tokio::test]
async fn imports_bound_encoded_bytes_and_empty_value_counts_and_preserve_large_values() {
    let (cp, seen, _) = control_plane().await;
    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    let plane = SessionPlane {
        plane: for_org(&cp, ORG).await.unwrap(),
        org: org_public(ORG),
        session: SessionId::new(),
    };
    let mut seeder = StorageSeeder::new(&plane);
    for i in 0..129 {
        seeder
            .value(format!("empty-{i}"), String::new())
            .await
            .unwrap();
    }
    seeder.finish().await.unwrap();
    let stored = batches(&seen);
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0]["operations"].as_array().unwrap().len(), 128);
    assert_eq!(stored[1]["operations"].as_array().unwrap().len(), 1);
    seen.lock().commands.clear();

    let mut seeder = StorageSeeder::new(&plane);
    for i in 0..5 {
        seeder
            .value(format!("large-{i}"), "v".repeat(256 * 1024))
            .await
            .unwrap();
    }
    // JSON escaping exceeds the batch limit, but the value remains legal.
    let escaped = "\u{1}".repeat(256 * 1024);
    seeder
        .value("escaped".into(), escaped.clone())
        .await
        .unwrap();
    seeder.finish().await.unwrap();
    let stored = batches(&seen);
    assert_eq!(stored.len(), 2);
    assert_eq!(
        stored
            .iter()
            .map(|b| b["operations"].as_array().unwrap().len())
            .sum::<usize>(),
        5
    );
    for batch in &stored {
        assert!(session_plane::json_len(batch) <= STORAGE_BATCH_MAX_BYTES);
        assert!(batch["operations"].as_array().unwrap().len() <= STORAGE_BATCH_MAX_OPERATIONS);
    }
    let single = seen
        .lock()
        .commands
        .iter()
        .find(|(_, command, _)| command == "storage")
        .unwrap()
        .2
        .clone();
    assert_eq!(single["value"], escaped);
}

#[tokio::test]
async fn an_older_gateway_keeps_the_single_operation_path_and_empty_imports_send_nothing() {
    let (cp, seen, _) = control_plane().await;
    let plane = SessionPlane {
        plane: for_org(&cp, ORG).await.unwrap(),
        org: org_public(ORG),
        session: SessionId::new(),
    };
    // Org setup may already discover runtime support while publishing its
    // catalog. Measure only this import's discovery and storage requests.
    let before = seen.lock().capability_reads;
    StorageSeeder::new(&plane).finish().await.unwrap();
    assert!(seen.lock().commands.is_empty());
    assert_eq!(seen.lock().capability_reads, before);
    let mut seeder = StorageSeeder::new(&plane);
    for i in 0..10 {
        seeder.value(format!("key-{i}"), "v".into()).await.unwrap();
    }
    seeder.finish().await.unwrap();
    assert!(batches(&seen).is_empty());
    assert_eq!(
        seen.lock()
            .commands
            .iter()
            .filter(|(_, c, _)| c == "storage")
            .count(),
        10
    );
    assert_eq!(seen.lock().capability_reads, before + 1);
    StorageSeeder::new(&plane).finish().await.unwrap();
    assert_eq!(seen.lock().capability_reads, before + 1);
    assert_eq!(seen.lock().commands.len(), 10);
}
