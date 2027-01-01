use super::*;
use crate::storage::custody::{catalog::Catalog, publication, snapshot};
use object_store::{ObjectStoreExt, PutMultipartOptions};
use std::os::unix::fs::PermissionsExt;

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
fn entry(index: u64, ack: u64) -> crate::types::Entry {
    crate::types::Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(crate::state::Command::FeedAcked {
            through: (ack, 0),
        }),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_pitr_reads_between_bases_and_refuses_a_missing_captured_tail() {
    use crate::state::Command;
    let root = private_dir();
    let raw = crate::store::Store::native_local(root.path()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.initialize_profile(2).unwrap();
    let state = crate::state::ShardState {
        last_applied: Some(entry(0, 7).log_id),
        clock_ms: 10,
        feed: crate::control::Feed {
            acked: (7, 0),
            ..Default::default()
        },
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: Default::default(),
        snapshot_id: "captured-pitr".into(),
    };
    let scratch = private_dir();
    let context = snapshot::prepare(&catalog.gate().unwrap(), 0, &state, 100, 10, 1 << 20).unwrap();
    publication::snapshot(
        &catalog,
        &raw,
        context.write(scratch.path(), &meta).unwrap(),
    )
    .await
    .unwrap();
    {
        let gate = catalog.gate().unwrap();
        gate.register_stream(&[1]).unwrap();
        gate.initialized().unwrap();
    }
    // A timestamped synthetic no-op bounds the feed acknowledgement without
    // involving a provider, executor or original local checkpoint/WAL.
    let timed = |index, ack, now_ms| {
        let mut e = entry(index, ack);
        let command = Command::Batch {
            commands: vec![
                Command::FeedAcked { through: (ack, 0) },
                Command::DeleteSession {
                    session: everruns_contracts::typed_id::SessionId::new(),
                    now_ms,
                },
            ],
        };
        let mut gate = catalog.gate().unwrap();
        let frames: Vec<_> = crate::storage::custody::command::PreparedCommand::encode(
            &command,
            4,
            100,
            1 << 20,
            100,
        )
        .unwrap()
        .framed(&raw, &mut gate, now_ms, 100, 1 << 20, 100)
        .unwrap()
        .collect();
        assert_eq!(frames.len(), 1);
        gate.validate_objects(
            &crate::storage::custody::objects::LocalObjects::open(&raw).unwrap(),
            &frames,
            100,
        )
        .unwrap();
        gate.admit_frames(&frames, now_ms).unwrap();
        e.payload = openraft::EntryPayload::Normal(frames[0].clone());
        gate.bind_entries(&[e.clone()]).unwrap();
        e
    };
    publication::log(&catalog, &raw, 0, 0, vec![timed(1, 8, 20)])
        .await
        .unwrap();
    publication::log(&catalog, &raw, 0, 0, vec![timed(2, 9, 30)])
        .await
        .unwrap();
    let managed = crate::storage::custody::backend::guarded(&raw, &catalog).unwrap();
    let feed = |index| crate::dp::FeedRecord {
        index,
        ordinal: 0,
        org_id: "synthetic-org".into(),
        at_unix_ms: 20,
        labels: Default::default(),
        record: crate::dp::Record::ConfigApplied { version: 1 },
    };
    managed.put_feed("shard-0", 1, &[feed(1)]).await.unwrap();
    let output = private_dir();
    let lease = catalog.backup_lease().unwrap();
    catalog
        .capture_backup(&lease, output.path(), 1 << 20)
        .await
        .unwrap();
    let reader = NativeBackupReader::open(root.path(), output.path()).unwrap();
    assert_eq!(
        reader
            .view()
            .feed_page("shard-0", 1, None, 256)
            .await
            .unwrap()
            .len(),
        1
    );
    managed.put_feed("shard-0", 1, &[feed(3)]).await.unwrap();
    assert_eq!(
        reader
            .view()
            .feed_page("shard-0", 1, None, 256)
            .await
            .unwrap()
            .len(),
        1,
        "a later native feed object is not in the sealed backup selection"
    );
    assert_eq!(
        managed
            .feed_page("shard-0", 1, Some((1, 0)), 256)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        reader
            .view()
            .feed_page("shard-0", 1, Some((1, 0)), 256)
            .await
            .unwrap()
            .is_empty(),
        "only the live reader can advance into the later feed archive"
    );
    let historical = reader.restore_at(0, 25).await.unwrap();
    assert_eq!(historical.last, 1);
    assert_eq!(historical.state.feed.acked, (8, 0));
    assert_eq!(historical.replayed, 1);
    assert_eq!(
        reader.restore_prefix(0).await.unwrap().state.feed.acked,
        (9, 0)
    );
    assert!(reader.restore_at(0, 9).await.is_err());
    assert_eq!(
        reader.restore_at(0, 31).await.unwrap().state.feed.acked,
        (9, 0)
    );
    // Later physical history is not in this sealed backup's namespace view.
    publication::log(&catalog, &raw, 0, 0, vec![timed(3, 10, 40)])
        .await
        .unwrap();
    assert_eq!(
        reader.restore_at(0, 25).await.unwrap().state.feed.acked,
        (8, 0)
    );
    raw.inner.delete(&raw.log_key(0, 0, 2, 2)).await.unwrap();
    assert!(
        reader.restore_at(0, 25).await.is_err(),
        "an old point cannot hide an incomplete captured tail"
    );
    let captured_feed = raw.key("feed/shard-0/1/00000000000000000001-0000000000-00000000000000000001-0000000000.native1.json");
    raw.inner
        .put(&captured_feed, b"corrupt synthetic archive".to_vec().into())
        .await
        .unwrap();
    assert!(
        reader
            .view()
            .feed_page("shard-0", 1, None, 256)
            .await
            .is_err(),
        "captured feed integrity is checked before replay"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_backup_replays_only_selected_prefix_and_never_gains_writer_authority() {
    let root = private_dir();
    let raw = crate::store::Store::native_local(root.path()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.initialize_profile(2).unwrap();
    let scratch = private_dir();
    let state = crate::state::ShardState {
        last_applied: Some(entry(0, 7).log_id),
        clock_ms: 10,
        feed: crate::control::Feed {
            acked: (7, 0),
            ..Default::default()
        },
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: Default::default(),
        snapshot_id: "captured".into(),
    };
    let context = snapshot::prepare(&catalog.gate().unwrap(), 0, &state, 100, 10, 1 << 20).unwrap();
    let checkpoint = context.write(scratch.path(), &meta).unwrap();
    publication::snapshot(&catalog, &raw, checkpoint)
        .await
        .unwrap();
    {
        let gate = catalog.gate().unwrap();
        gate.register_stream(&[1]).unwrap();
        gate.initialized().unwrap();
    }
    publication::log(&catalog, &raw, 0, 0, vec![entry(1, 8)])
        .await
        .unwrap();
    let output = private_dir();
    let lease = catalog.backup_lease().unwrap();
    catalog
        .capture_backup(&lease, output.path(), 1 << 20)
        .await
        .unwrap();

    // Later durable writes are deliberately absent from the old capture.
    publication::log(&catalog, &raw, 0, 0, vec![entry(2, 9)])
        .await
        .unwrap();
    let reader = NativeBackupReader::open(root.path(), output.path()).unwrap();
    let foreign = private_dir();
    Catalog::create(&foreign.path().join(".custody"))
        .unwrap()
        .initialize_profile(2)
        .unwrap();
    assert!(
        NativeBackupReader::open(foreign.path(), output.path()).is_err(),
        "a valid catalogue cannot bless another root"
    );
    let restored = reader.restore_prefix(0).await.unwrap();
    assert_eq!(restored.last, 1);
    assert_eq!(restored.state.feed.acked, (8, 0));
    let view = reader.view();
    assert!(view.get_log(0, 0, 2, 2).await.is_err());
    assert!(
        view.inner
            .head(&view.key(".custody/catalog.db"))
            .await
            .is_err()
    );
    assert!(
        view.inner
            .head(&view.key(".native-store-id"))
            .await
            .is_err()
    );
    let key = view.key("exports/never-created");
    assert!(
        view.inner
            .put(&key, b"synthetic".to_vec().into())
            .await
            .is_err()
    );
    assert!(
        view.inner
            .put_multipart_opts(&key, PutMultipartOptions::default())
            .await
            .is_err()
    );
    assert!(
        view.inner
            .copy(&raw.log_key(0, 0, 1, 1), &key)
            .await
            .is_err()
    );
    assert!(view.inner.delete(&raw.log_key(0, 0, 1, 1)).await.is_err());
    assert!(!root.path().join("exports/never-created").exists());

    // A quiet-looking missing final range is an error because the catalogue
    // independently witnessed it. A later physical, unselected range is hidden.
    raw.inner.delete(&raw.log_key(0, 0, 1, 1)).await.unwrap();
    assert!(reader.restore_prefix(0).await.is_err());
    drop(lease);
    let db = output.path().join("catalog.db");
    use std::io::{Seek, SeekFrom, Write};
    let mut file = OpenOptions::new().write(true).open(&db).unwrap();
    file.seek(SeekFrom::Start(100)).unwrap();
    file.write_all(b"corrupt").unwrap();
    assert!(
        reader
            .view()
            .inner
            .head(&raw.log_key(0, 0, 2, 2))
            .await
            .is_err()
    );
    assert!(NativeBackupReader::open(root.path(), output.path()).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_metadata_import_does_not_bless_unselected_or_later_physical_pins() {
    use crate::storage::custody::{migration_metadata, pins};
    let source = private_dir();
    let raw = crate::store::Store::native_local(source.path()).unwrap();
    let catalog = Catalog::create(&source.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.initialize_profile(2).unwrap();
    pins::put_with_mode(
        &catalog,
        &raw,
        "packs-pinned/42.json".into(),
        b"[]".to_vec(),
        false,
    )
    .await
    .unwrap();
    let capture = private_dir();
    let lease = catalog.backup_lease().unwrap();
    catalog
        .capture_backup(&lease, capture.path(), 1 << 20)
        .await
        .unwrap();
    drop(lease);
    // Simulate a file before its publication transaction, and a later valid
    // publication. Neither belongs to the old backup's selected catalogue.
    raw.put_object(
        "packs-pinned/43.json",
        b"unselected invalid fixture".to_vec(),
    )
    .await
    .unwrap();
    pins::put_with_mode(
        &catalog,
        &raw,
        "packs-pinned/44.json".into(),
        b"[]".to_vec(),
        false,
    )
    .await
    .unwrap();
    let reader = NativeBackupReader::open(source.path(), capture.path()).unwrap();
    let selected = reader.selected_metadata().unwrap();
    assert_eq!(selected.len(), 1);
    let target = private_dir();
    let output = crate::store::Store::native_local(target.path()).unwrap();
    std::fs::create_dir(target.path().join("packs-pinned")).unwrap();
    for name in ["42.json", "43.json", "44.json"] {
        let from = source.path().join("packs-pinned").join(name);
        let to = target.path().join("packs-pinned").join(name);
        std::fs::copy(&from, &to).unwrap();
        std::fs::File::open(to)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(from.metadata().unwrap().modified().unwrap()),
            )
            .unwrap();
    }
    let imported = Catalog::create(&target.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    imported.initialize_profile(2).unwrap();
    let stats = migration_metadata::import_selected(&imported, &output, Some(&selected))
        .await
        .unwrap();
    assert_eq!(stats.pins, 1);
    let capture = private_dir();
    let lease = imported.backup_lease().unwrap();
    imported
        .capture_backup(&lease, capture.path(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        NativeBackupReader::open(target.path(), capture.path())
            .unwrap()
            .selected_metadata()
            .unwrap()
            .len(),
        1
    );
    std::fs::write(target.path().join("packs-pinned/42.json"), b"[ ]").unwrap();
    assert!(
        migration_metadata::import_selected(&imported, &output, Some(&selected))
            .await
            .is_err()
    );
}
