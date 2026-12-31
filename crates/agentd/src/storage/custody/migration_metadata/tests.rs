use super::*;
use crate::{
    event_custody::{Entry, Manifest},
    packs::{PackBuilder, PackId},
};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, UNIX_EPOCH},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_metadata_import_preserves_large_closure_age_and_real_collection() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let raw = Store::native_local(root.path()).unwrap();
    let session = SessionId::new();
    let mut segments = Vec::new();
    for sequence in 1..=300 {
        let mut event = Event::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: TurnId::new(),
                input_message_id: MessageId::new(),
            },
        );
        event.sequence = Some(sequence);
        let mut pack = PackBuilder::new(PackId::new(0, 1, 1));
        segments.push(pack.add(&[event], 0).unwrap());
        raw.put_pack(pack).await.unwrap();
    }
    let mut head = None;
    for page in segments.chunks(128) {
        head = Some(raw.put_event_index(head, page.to_vec()).await.unwrap());
    }
    let manifest = Manifest {
        version: 1,
        source: "shard-0".into(),
        incarnation: 1,
        entries: vec![Entry {
            index: 10,
            ordinal: 0,
            org: "synthetic".into(),
            session,
            branch: 0,
            from: 1,
            to: 300,
            types: vec!["session.activated".into()],
            segments: vec![],
            segment_index: head,
            max_public_row_bytes: 1024,
        }],
    };
    let digest = raw.put_event_manifest(manifest).await.unwrap();
    raw.put_object("packs-pinned/42.json", b"[]".to_vec())
        .await
        .unwrap();
    std::fs::File::open(root.path().join("packs-pinned/42.json"))
        .unwrap()
        .set_times(
            std::fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        )
        .unwrap();
    let mut orphan = PackBuilder::new(PackId::new(0, 1, 1));
    let mut event = Event::new(
        SessionId::new(),
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let orphan_ref = orphan.add(&[event], 0).unwrap();
    raw.put_pack(orphan).await.unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.initialize_profile(2).unwrap();
    let managed = super::super::backend::guarded(&raw, &catalog).unwrap();
    assert!(
        managed.event_manifest(&digest).await.is_err(),
        "a legacy file is not a native receipt"
    );
    let stats = import(&catalog, &raw).await.unwrap();
    assert_eq!(stats.indexes, 3);
    assert_eq!(stats.manifests, 1);
    let read = managed.event_manifest(&digest).await.unwrap();
    let (mut cursor, mut count) = (1, 0);
    while cursor <= 300 {
        let page = managed
            .custody_segment_window(&read.entries[0], cursor)
            .await
            .unwrap();
        assert!(!page.is_empty(), "a migrated index page is missing");
        for segment in page {
            assert_eq!(segment.from, cursor);
            cursor = segment.to + 1;
            count += 1;
        }
    }
    assert_eq!(count, 300, "all three windows must remain readable");
    let again = import(&catalog, &raw).await.unwrap();
    assert_eq!(again.pins, stats.pins);
    let db = everruns::sqlite::open_posix_read_only(
        root.path()
            .join(".custody/catalog.db")
            .canonicalize()
            .unwrap(),
    )
    .unwrap();
    let stored: i64 = db
        .query_row(
            "SELECT stored FROM pins WHERE name='packs-pinned/42.json'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, 1_700_000_000_000,
        "migration must not restart retention age"
    );
    drop(db);
    let swept = super::super::collector::packs(
        &catalog,
        &raw,
        Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 9 * 86400000,
    )
    .await
    .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "the actual unrelated orphan must be reclaimed"
    );
    use object_store::ObjectStoreExt;
    assert!(
        raw.inner
            .head(&raw.pack_key(orphan_ref.pack.unwrap()))
            .await
            .is_err()
    );
    for segment in segments {
        assert!(
            raw.inner
                .head(&raw.pack_key(segment.pack.unwrap()))
                .await
                .is_ok()
        );
    }
    catalog.gate().unwrap().register_stream(&[1]).unwrap();
    assert!(
        import(&catalog, &raw).await.is_err(),
        "never import into an active registered namespace"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_legacy_metadata_stops_without_becoming_a_native_receipt() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::native_local(root.path()).unwrap();
    raw.put_object("event-custody-index/not-a-digest.json", b"{}".to_vec())
        .await
        .unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    catalog.initialize_profile(2).unwrap();
    assert!(import(&catalog, &raw).await.is_err());
    assert!(catalog.require_import_target().is_ok());
    use object_store::ObjectStoreExt;
    let managed = super::super::backend::guarded(&raw, &catalog).unwrap();
    assert!(
        managed
            .inner
            .head(&managed.key("event-custody-index/not-a-digest.json"))
            .await
            .is_err()
    );
}
