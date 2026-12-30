use super::*;
use crate::storage::custody::collector;
use crate::store::Store;
use std::time::Duration;

fn catalog(root: &Path) -> Catalog {
    let catalog = Catalog::create(&root.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.gate().unwrap().register_stream(&[1, 2]).unwrap();
    catalog.gate().unwrap().initialized().unwrap();
    catalog
}

#[tokio::test]
async fn every_live_owner_blocks_pause_and_new_node_ids_cannot_enter_a_paused_stream() {
    let root = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let first = catalog.actor(1).await.unwrap();
    let second = catalog.actor(2).await.unwrap();
    let unknown = {
        let mut gate = catalog.gate().unwrap();
        let intent = gate
            .fixture_prepare([1; 32], ["packs/unknown".into()], 1, 10)
            .unwrap();
        gate.fixture_queued(&intent, 2).unwrap();
        intent.id
    };
    assert!(catalog.freeze().await.is_err());
    assert!(catalog.gate().unwrap().protected("packs/unknown").unwrap());
    drop(first);
    assert!(catalog.freeze().await.is_err());
    drop(second);
    let frozen = catalog.freeze().await.unwrap();
    assert!(catalog.actor(3).await.is_err());
    assert!(catalog.clone().scoped(0, 1).actor(4).await.is_err());
    assert!(catalog.gate().is_err());
    assert_eq!(
        frozen.catalog.gate().unwrap().phase(unknown).unwrap(),
        Some(Phase::Queued)
    );
    assert!(
        frozen.catalog.actor(3).await.is_err(),
        "a recovery capability is not a live-writer capability"
    );
    assert!(
        catalog.resume_frozen().await.is_err(),
        "one linear recovery owner, including a store with no active actors"
    );
    drop(frozen);
    assert!(
        catalog.actor(3).await.is_err(),
        "drop/crash cannot silently clear the durable pause"
    );
    let resumed = catalog.resume_frozen().await.unwrap();
    assert!(
        resumed
            .catalog
            .gate()
            .unwrap()
            .protected("packs/unknown")
            .unwrap()
    );
    resumed.abort().await.unwrap();
    let active = catalog.actor(3).await.unwrap();
    assert!(active.check_owned().is_ok());
    assert!(catalog.gate().unwrap().protected("packs/unknown").unwrap());
}

#[tokio::test]
async fn a_paused_scope_does_not_globally_pin_unrelated_data_or_other_shard_owners() {
    let root = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let other = catalog.clone().scoped(1, 0).actor(7).await.unwrap();
    let frozen = catalog.freeze().await.unwrap();
    assert!(other.check_owned().is_ok());
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(1, 0, 7));
    let session = everruns_contracts::typed_id::SessionId::new();
    let mut event = everruns_core::events::Event::new(
        session,
        Default::default(),
        everruns_core::events::InputMessageData::new(everruns_core::RuntimeMessage::user(
            "synthetic",
        )),
    );
    event.sequence = Some(1);
    let reference = pack.add(&[event], 0).unwrap();
    raw.put_pack(pack).await.unwrap();
    let unscoped = Catalog::open(&root.path().join(".custody")).unwrap();
    assert_eq!(
        collector::packs(
            &unscoped,
            &raw,
            Duration::from_secs(7 * 86400),
            crate::node::now_ms() + 10 * 86_400_000
        )
        .await
        .unwrap()
        .deleted,
        1
    );
    assert!(
        !root
            .path()
            .join(
                crate::storage::custody::relative(&raw, &raw.pack_key(reference.pack.unwrap()))
                    .unwrap()
            )
            .exists()
    );
    frozen.abort().await.unwrap();
    assert!(other.check_owned().is_ok());
}

#[tokio::test]
async fn unknown_actor_entries_and_replaced_recovery_mutex_fail_closed_without_repairs() {
    let root = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let unknown = root.path().join(".custody/actors/unknown");
    std::fs::write(&unknown, b"opaque").unwrap();
    assert!(catalog.freeze().await.is_err());
    assert_eq!(std::fs::read(&unknown).unwrap(), b"opaque");
    assert!(
        catalog.gate().is_ok(),
        "no partial pause on failed inventory"
    );
    std::fs::remove_file(unknown).unwrap(); // Only this synthetic fixture's injected entry.
    let frozen = catalog.freeze().await.unwrap();
    let mutex = root.path().join(".custody/actors/0-recovery.lock");
    std::fs::rename(&mutex, root.path().join("preserved-lock")).unwrap();
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&mutex)
        .unwrap();
    assert!(frozen.abort().await.is_err());
    assert!(
        catalog.actor(1).await.is_err(),
        "failed abort cannot clear the persisted fence"
    );
}

#[tokio::test]
async fn an_owned_recovery_worker_outlives_its_caller_and_mutex_replacement_cannot_forge_resume() {
    let root = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let frozen = catalog.freeze().await.unwrap();
    let worker = frozen.catalog.clone();
    drop(frozen);
    assert!(
        catalog.resume_frozen().await.is_err(),
        "the owned worker, not its original caller, must retain recovery exclusivity"
    );
    drop(worker);
    let frozen = catalog.resume_frozen().await.unwrap();
    let mutex = root.path().join(".custody/actors/0-recovery.lock");
    std::fs::rename(&mutex, root.path().join("preserved-native-mutex")).unwrap();
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&mutex)
        .unwrap();
    assert!(
        catalog.resume_frozen().await.is_err(),
        "a replacement mutex is not the recorded recovery lock domain"
    );
    assert!(frozen.abort().await.is_err());
}

#[tokio::test]
async fn wal_owned_io_keeps_its_native_actor_after_the_last_wal_caller_drops() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let actor = catalog.actor(1).await.unwrap();
    let custody =
        crate::storage::custody::AppendCustody::new(catalog.clone().with_actor(actor).unwrap());
    let wal = crate::wal::Wal::open(local.path().join("wal"))
        .unwrap()
        .with_custody(custody);
    let io = crate::wal::tests::retain_owned_io(&wal);
    drop(wal);
    assert!(
        catalog.freeze().await.is_err(),
        "the actual shared fsync/diagnostics resource still owns native custody"
    );
    drop(io);
    catalog.freeze().await.unwrap().abort().await.unwrap();
}

#[tokio::test]
async fn recovery_wal_io_keeps_the_recovery_lease_without_a_live_actor() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let frozen = catalog.freeze().await.unwrap();
    let custody = crate::storage::custody::AppendCustody::new(frozen.catalog.clone());
    assert!(custody.actor().is_none());
    let wal = crate::wal::Wal::open(local.path().join("wal"))
        .unwrap()
        .with_custody(custody);
    let io = crate::wal::tests::retain_owned_io(&wal);
    drop(wal);
    drop(frozen);
    assert!(
        catalog.resume_frozen().await.is_err(),
        "recovery fsync work retains its own distinct capability"
    );
    drop(io);
    catalog
        .resume_frozen()
        .await
        .unwrap()
        .abort()
        .await
        .unwrap();
}

#[tokio::test]
async fn a_replaced_slot_cannot_hide_a_live_owner_from_recovery_or_reacquisition() {
    let root = tempfile::tempdir().unwrap();
    let catalog = catalog(root.path());
    let old = catalog.actor(1).await.unwrap();
    let slot = root.path().join(".custody/actors/0-1.lease");
    let saved = root.path().join("preserved-live-slot");
    std::fs::rename(&slot, &saved).unwrap();
    std::fs::copy(&saved, &slot).unwrap();
    assert!(old.check_owned().is_err());
    assert!(
        catalog.actor(1).await.is_err(),
        "cold acquisition cannot rebind the still-owned node to a copied inode"
    );
    assert!(
        catalog.freeze().await.is_err(),
        "filesystem listing alone cannot prove all native owners closed"
    );
    assert!(
        catalog.gate().is_ok(),
        "a failed inventory must not publish a recovery pause"
    );
}
