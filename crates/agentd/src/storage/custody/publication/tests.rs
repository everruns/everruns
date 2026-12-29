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
    let payload =
        crate::restore_points::log_payload(serde_json::to_vec(&entries).unwrap()).unwrap();
    let hash = {
        let mut h = Sha256::new();
        for b in payload.iter() {
            h.update(b);
        }
        <[u8; 32]>::from(h.finalize())
    };
    let key = crate::storage::custody::relative(&store, &store.log_key(2, 3, 4, 4)).unwrap();
    gate.stage_log(&key, hash, payload.content_length(), &entries)
        .unwrap();
    assert!(gate.transfer(id, 3).is_err(), "pending is not published");
    LocalObjects::open(&store)
        .unwrap()
        .publish(&key, &payload, hash)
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
async fn native_publication_is_create_only_and_cleans_its_own_staging_on_conflict() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let objects = LocalObjects::open(&store).unwrap();
    let first = object_store::PutPayload::from(b"first bytes".to_vec());
    let hash = Sha256::digest(b"first bytes").into();
    objects
        .publish("shards/0/log/i0/fixture.json", &first, hash)
        .unwrap();
    objects
        .publish("shards/0/log/i0/fixture.json", &first, hash)
        .unwrap();
    let second = object_store::PutPayload::from(b"other bytes".to_vec());
    assert!(
        objects
            .publish(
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
