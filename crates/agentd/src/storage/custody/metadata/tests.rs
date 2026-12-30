//! Synthetic immutable metadata/pack fixtures; no production bodies or providers.
use super::*;
use crate::storage::custody::{backend, collector, command::PreparedCommand};
use crate::{
    event_custody::{Entry, Manifest},
    packs::{PackBuilder, PackId},
    state::Command,
};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use object_store::{ObjectStoreExt, PutMode};
use std::{collections::BTreeSet, time::Duration};

fn fixture(root: &std::path::Path) -> (Store, Store, Catalog) {
    let raw = Store::open(url::Url::from_directory_path(root).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let store = backend::guarded(&raw, &catalog).unwrap();
    (raw, store, catalog)
}
fn pack(session: SessionId, sequence: i32) -> (PackBuilder, crate::store::SegRef) {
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
    let segment = pack.add(&[event], 0).unwrap();
    (pack, segment)
}
fn manifest(session: SessionId, to: i32, index: String) -> Manifest {
    Manifest {
        version: 1,
        source: "shard-0".into(),
        incarnation: 1,
        entries: vec![Entry {
            index: 10,
            ordinal: 0,
            org: "synthetic-org".into(),
            session,
            branch: 0,
            from: 1,
            to,
            types: vec!["session.activated".into()],
            segments: vec![],
            segment_index: Some(index),
            max_public_row_bytes: 1024,
        }],
    }
}
fn claim(digest: String) -> Command {
    Command::FeedCustodyReady {
        incarnation: 1,
        expected_acked: (0, 0),
        start: (10, 0),
        through: (10, 0),
        manifest_sha256: digest,
    }
}

#[tokio::test]
async fn an_early_pin_and_unselected_physical_index_cannot_authorize_ready() {
    let root = tempfile::tempdir().unwrap();
    let (raw, store, catalog) = fixture(root.path());
    let session = SessionId::new();
    let (future, segment) = pack(session, 1);
    assert!(
        store.put_event_index(None, vec![segment]).await.is_err(),
        "future pin is not durable data"
    );
    store.put_pack(future).await.unwrap();
    let index = store.put_event_index(None, vec![segment]).await.unwrap();
    assert_eq!(
        store.put_event_index(None, vec![segment]).await.unwrap(),
        index
    );
    // A copied manifest without a selected typed descriptor stays hidden.
    let value = manifest(session, 1, index.clone());
    let bytes = serde_json::to_vec(&value).unwrap();
    let digest = crate::event_custody::hash(&bytes);
    let name = key(&digest, false).unwrap();
    raw.put_object(&name, bytes.clone()).await.unwrap();
    assert!(store.inner.head(&store.key(&name)).await.is_err());
    assert!(
        PreparedCommand::encode(&claim(digest.clone()), 10, 100, 1 << 20, 100)
            .unwrap()
            .framed(&raw, &mut catalog.gate().unwrap(), 10, 100, 32 << 10, 100)
            .is_err()
    );
    let pin = format!("feed-custody/{digest}.json");
    store
        .put_object(
            &pin,
            serde_json::to_vec(&BTreeSet::<PackId>::new()).unwrap(),
        )
        .await
        .unwrap();
    store
        .inner
        .put_opts(
            &store.key(&name),
            bytes.clone().into(),
            PutMode::Create.into(),
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .inner
            .put_opts(&store.key(&name), bytes.into(), PutMode::Create.into())
            .await,
        Err(object_store::Error::AlreadyExists { .. })
    ));
    let frames = PreparedCommand::encode(&claim(digest.clone()), 10, 100, 1 << 20, 100)
        .unwrap()
        .framed(&raw, &mut catalog.gate().unwrap(), 10, 100, 32 << 10, 100)
        .unwrap()
        .collect::<Vec<_>>();
    let gate = catalog.gate().unwrap();
    gate.validate_objects(&LocalObjects::open(&raw).unwrap(), &frames, 100)
        .unwrap();
    drop(gate);
    assert!(store.event_manifest(&digest).await.is_ok());
    let mut wrong = Claim {
        digest,
        incarnation: 2,
        start: (10, 0),
        through: (10, 0),
    };
    assert!(catalog.gate().unwrap().feed_claim(&raw, &wrong).is_err());
    wrong.incarnation = 1;
    wrong.start = (11, 0);
    assert!(catalog.gate().unwrap().feed_claim(&raw, &wrong).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_inductive_pages_keep_over_256_real_pack_roots_and_reclaim_a_real_orphan() {
    let root = tempfile::tempdir().unwrap();
    let (raw, store, catalog) = fixture(root.path());
    let session = SessionId::new();
    let mut refs = Vec::new();
    for sequence in 1..=300 {
        let (pack, segment) = pack(session, sequence);
        store.put_pack(pack).await.unwrap();
        refs.push(segment);
    }
    assert_eq!(
        refs.iter()
            .filter_map(|seg| seg.pack)
            .collect::<BTreeSet<_>>()
            .len(),
        300
    );
    let mut index = None;
    for page in refs.chunks(128) {
        index = Some(store.put_event_index(index, page.to_vec()).await.unwrap());
    }
    let digest = store
        .put_event_manifest(manifest(session, 300, index.unwrap()))
        .await
        .unwrap();
    // Legacy manifests can carry a large direct closure rather than index
    // pages. The page-size limit must not reject this valid old wire shape.
    let mut legacy = manifest(session, 300, String::new());
    legacy.entries[0].segment_index = None;
    legacy.entries[0].segments = refs.clone();
    let legacy_digest = store.put_event_manifest(legacy).await.unwrap();
    let legacy_read = store.event_manifest(&legacy_digest).await.unwrap();
    assert_eq!(
        store
            .custody_segment_window(&legacy_read.entries[0], 1)
            .await
            .unwrap()
            .len(),
        300
    );
    PreparedCommand::encode(&claim(legacy_digest), 10, 1000, 1 << 20, 100)
        .unwrap()
        .framed(&raw, &mut catalog.gate().unwrap(), 10, 1000, 32 << 10, 100)
        .unwrap();
    let command = claim(digest.clone());
    let stream = PreparedCommand::encode(&command, 10, 1000, 1 << 20, 100)
        .unwrap()
        .framed(&raw, &mut catalog.gate().unwrap(), 10, 1000, 32 << 10, 100)
        .unwrap();
    let frames = stream.collect::<Vec<_>>();
    catalog
        .gate()
        .unwrap()
        .validate_objects(&LocalObjects::open(&raw).unwrap(), &frames, 1000)
        .unwrap();
    let (orphan, orphan_segment) = pack(SessionId::new(), 1);
    store.put_pack(orphan).await.unwrap();
    let swept = collector::packs(
        &catalog,
        &raw,
        Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 10 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "typed feed roots retain their explicit existing custody, not unrelated data"
    );
    assert!(
        raw.inner
            .head(&raw.pack_key(orphan_segment.pack.unwrap()))
            .await
            .is_err()
    );
    for reference in &refs {
        assert!(
            raw.inner
                .head(&raw.pack_key(reference.pack.unwrap()))
                .await
                .is_ok()
        );
    }
    let loaded = store.event_manifest(&digest).await.unwrap();
    assert_eq!(
        store
            .custody_segment_window(&loaded.entries[0], 299)
            .await
            .unwrap()
            .last()
            .unwrap()
            .to,
        300
    );
    assert_eq!(store.load(session, &refs, 1, 300).await.unwrap().len(), 300);
}

#[tokio::test]
async fn invalid_indirect_bounds_wrong_branch_and_opaque_metadata_remain_unselected() {
    let root = tempfile::tempdir().unwrap();
    let (_raw, store, _catalog) = fixture(root.path());
    let session = SessionId::new();
    let (pack, seg) = pack(session, 1);
    store.put_pack(pack).await.unwrap();
    let index = store.put_event_index(None, vec![seg]).await.unwrap();
    let mut wrong = manifest(session, 1, index.clone());
    wrong.entries[0].branch = 9;
    assert!(store.put_event_manifest(wrong).await.is_err());
    let mut gap = manifest(session, 2, index);
    gap.entries[0].from = 2;
    assert!(store.put_event_manifest(gap).await.is_err());
    for bytes in [b"{}".to_vec(), b"{\"version\":9}".to_vec()] {
        let digest = crate::event_custody::hash(&bytes);
        assert!(
            store
                .inner
                .put_opts(
                    &store.key(&key(&digest, false).unwrap()),
                    bytes.into(),
                    PutMode::Create.into()
                )
                .await
                .is_err()
        );
    }
}
