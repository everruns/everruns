use super::*;
use crate::state::Command;
use crate::storage::custody::{
    catalog::{Catalog, Phase},
    command::PreparedCommand,
    objects::LocalObjects,
};

#[tokio::test]
async fn interrupted_publication_survives_reopen_and_conflicting_retry_never_clears_roots() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let path = root.path().join("custody");
    let catalog = Catalog::create(&path).unwrap().scoped(2, 3);
    let mut gate = catalog.gate().unwrap();
    // Actual source-bound producer; its zero-ref control command makes this
    // a publication-lifecycle fixture, not a data recovery claim.
    let stream = PreparedCommand::encode(&Command::FeedAcked { through: (7, 0) }, 2, 10, 4096, 10)
        .unwrap()
        .framed(&store, &mut gate, 1, 10, 4096, 10)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    gate.admit_frames(&frames, 2).unwrap();
    let entry = Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 4),
        payload: openraft::EntryPayload::Normal(frames[0].clone()),
    };
    let entries = vec![entry];
    let encoded = encode(&entries).unwrap();
    let hash = encoded.sha256;
    let key = crate::storage::custody::relative(&store, &store.log_key(2, 3, 4, 4)).unwrap();
    gate.stage_log(crate::storage::custody::catalog::WalPublication {
        name: &key,
        sha256: hash,
        bytes: encoded.payload.content_length(),
        entries: &entries,
        entry_hashes: &encoded.entry_hashes,
    })
    .unwrap();
    assert!(gate.transfer(id, 3).is_err(), "pending is not published");
    LocalObjects::open(&store)
        .unwrap()
        .publish(&gate, &key, &encoded.payload, hash)
        .unwrap();
    // Crash boundary: file is durable but source_live transaction has not run.
    drop(gate);
    drop(catalog);
    let reopened = Catalog::open(&path).unwrap().scoped(2, 3);
    assert!(reopened.gate().unwrap().transfer(id, 4).is_err());
    let wrong = reopened.clone().scoped(2, 4);
    assert!(log(&wrong, &store, 2, 3, entries.clone()).await.is_err());
    log(&reopened, &store, 2, 3, entries.clone()).await.unwrap();
    let gate = reopened.gate().unwrap();
    gate.transfer(id, 5).unwrap();
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Complete));
    drop(gate);
    // A changed source with the same immutable range is rejected before an
    // overwrite. The old sealed source and ownership remain available.
    let mut conflicting = entries;
    conflicting[0].payload = openraft::EntryPayload::Normal(Command::FeedAcked { through: (8, 0) });
    assert!(log(&reopened, &store, 2, 3, conflicting).await.is_err());
    let actual = store.get_log(2, 3, 4, 4).await.unwrap();
    assert_eq!(
        actual.as_ref(),
        serde_json::to_vec(&vec![Entry {
            log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 4),
            payload: openraft::EntryPayload::Normal(frames[0].clone())
        }])
        .unwrap()
    );
}

#[tokio::test]
async fn overlapping_ranges_must_preserve_entry_bytes_not_only_raft_log_identity() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let entry = |index, through| Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(Command::FeedAcked {
            through: (through, 0),
        }),
    };
    log(&catalog, &store, 0, 0, vec![entry(5, 1)])
        .await
        .unwrap();
    assert!(
        log(&catalog, &store, 0, 0, vec![entry(5, 2), entry(6, 3)])
            .await
            .is_err()
    );
    assert_eq!(
        store.shipped(0, 0).await.unwrap(),
        [(5, 5)],
        "no conflicting physical range was published"
    );
    let correct = vec![entry(5, 1), entry(6, 3)];
    log(&catalog, &store, 0, 0, correct.clone()).await.unwrap();
    assert_eq!(
        store.get_log(0, 0, 5, 6).await.unwrap().as_ref(),
        serde_json::to_vec(&correct).unwrap()
    );
}

#[tokio::test]
async fn index_zero_is_not_an_implicit_legacy_reference_bypass() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let entry = Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 0),
        payload: openraft::EntryPayload::Normal(Command::Stored {
            session: everruns_contracts::typed_id::SessionId::new(),
            seg: crate::store::SegRef::legacy(1, 2, 0),
        }),
    };
    assert!(log(&catalog, &store, 0, 0, vec![entry]).await.is_err());
    assert!(store.shipped(0, 0).await.unwrap().is_empty());
}

#[tokio::test]
async fn native_publication_is_create_only_and_cleans_its_own_staging_on_conflict() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let objects = LocalObjects::open(&store).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let gate = catalog.gate().unwrap();
    let first = object_store::PutPayload::from(b"first bytes".to_vec());
    let hash = Sha256::digest(b"first bytes").into();
    objects
        .publish(&gate, "shards/0/log/i0/fixture.json", &first, hash)
        .unwrap();
    objects
        .publish(&gate, "shards/0/log/i0/fixture.json", &first, hash)
        .unwrap();
    let second = object_store::PutPayload::from(b"other bytes".to_vec());
    assert!(
        objects
            .publish(
                &gate,
                "shards/0/log/i0/fixture.json",
                &second,
                Sha256::digest(b"other bytes").into()
            )
            .is_err()
    );
    let folder = root.path().join("shards/0/log/i0");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(
        std::fs::read(folder.join("fixture.json")).unwrap(),
        b"first bytes"
    );
}

#[tokio::test]
async fn frozen_archive_witness_retries_after_outage_without_reencoding() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let state = crate::state::ShardState {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            9,
        )),
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "frozen-retry".into(),
    };
    let context =
        super::super::snapshot::prepare(&catalog.gate().unwrap(), 0, &state, 100, 10, 1024)
            .unwrap();
    let captured = std::sync::Arc::new(context.write(local.path(), &meta).unwrap());
    let original = std::fs::read(local.path().join("current.snap")).unwrap();
    let (faulty, faults) = store.clone().with_test_faults("get::503:100").unwrap();
    assert!(snapshot(&catalog, &faulty, captured.clone()).await.is_err());
    assert!(faults.remaining() < 100);
    assert!(store.snapshot_copies(0).await.unwrap().is_empty());
    // The local name has disappeared; retry must use its retained exact file
    // and paged witness, not reopen a name or regenerate mutable state.
    std::fs::remove_file(local.path().join("current.snap")).unwrap();
    let published = snapshot(&catalog, &store, captured.clone()).await.unwrap();
    assert_eq!(
        snapshot(&catalog, &store, captured).await.unwrap(),
        published
    );
    let bytes = store.get_snapshot(&published).await.unwrap();
    assert_eq!(bytes.as_ref(), original);
    let restored = crate::sm::decode_archived_reader(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(restored.last_applied, meta.last_log_id);
}
