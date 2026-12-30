use super::super::{collector, objects::LocalObjects};
use super::*;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use std::time::Duration;

fn pack() -> (crate::packs::PackBuilder, crate::store::SegRef) {
    let mut pack = crate::packs::PackBuilder::new(PackId::new(0, 0, 1));
    let mut event = Event::new(
        SessionId::new(),
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let seg = pack.add(&[event], 0).unwrap();
    (pack, seg)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_pin_closes_a_stale_mark_then_expires_and_the_actual_pack_is_reclaimed() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let (pack, seg) = pack();
    store.put_pack(pack).await.unwrap();
    let key = super::super::relative(&store, &store.pack_key(seg.pack.unwrap())).unwrap();
    let objects = LocalObjects::open(&store).unwrap();
    let old_mark = objects.durable(&key).unwrap();
    put_with_mode(
        &catalog,
        &store,
        "packs-pinned/10.json".into(),
        serde_json::to_vec(&[seg.pack.unwrap()]).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert!(
        !objects
            .unlink(&catalog.gate().unwrap(), &key, old_mark)
            .unwrap()
    );
    let now = crate::node::now_ms() + 9 * 86_400_000;
    let result = collector::packs(&catalog, &store, Duration::from_secs(7 * 86400), now)
        .await
        .unwrap();
    assert_eq!(
        result.deleted, 1,
        "timed root is not a permanent/global pin"
    );
    assert!(!root.path().join(key).exists());
    assert!(!root.path().join("packs-pinned/10.json").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feed_pins_can_precede_future_upload_without_claiming_that_data_is_already_materialized() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let (future, seg) = pack();
    let bytes = serde_json::to_vec(&[seg.pack.unwrap()]).unwrap();
    assert!(
        put_with_mode(
            &catalog,
            &store,
            "packs-pinned/11.json".into(),
            bytes.clone(),
            false
        )
        .await
        .is_err(),
        "timed/history restore pins require data already durable"
    );
    let name = format!("feed-custody/{}.json", "1".repeat(64));
    put_with_mode(&catalog, &store, name, bytes, false)
        .await
        .unwrap();
    let key = super::super::relative(&store, &store.pack_key(seg.pack.unwrap())).unwrap();
    assert!(
        !root.path().join(&key).exists(),
        "feed pin is not a Ready/materialization receipt"
    );
    assert!(catalog.gate().unwrap().protected(&key).unwrap());
    store.put_pack(future).await.unwrap();
    let (orphan, _) = pack();
    store.put_pack(orphan).await.unwrap();
    let result = collector::packs(
        &catalog,
        &store,
        Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 9 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        result.deleted, 1,
        "unrelated actual orphan is not pinned by this feed"
    );
    assert!(root.path().join(&key).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_pin_metadata_is_reconciled_from_exact_physical_publication_not_age() {
    for published in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let store =
            Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
        let path = root.path().join(".custody");
        let catalog = Catalog::create(&path).unwrap();
        let (pack, seg) = pack();
        store.put_pack(pack).await.unwrap();
        let name = format!("feed-custody/{}.json", "2".repeat(64));
        let bytes = serde_json::to_vec(&[seg.pack.unwrap()]).unwrap();
        let sha = Sha256::digest(&bytes).into();
        let mut gate = catalog.gate().unwrap();
        gate.stage_pin(&store, &name, &bytes, sha, 2, &[seg.pack.unwrap()])
            .unwrap();
        if published {
            LocalObjects::open(&store)
                .unwrap()
                .publish(&gate, &name, &bytes.into(), sha)
                .unwrap();
        }
        drop(gate);
        drop(catalog);
        let reopened = Catalog::open(&path).unwrap();
        let key = super::super::relative(&store, &store.pack_key(seg.pack.unwrap())).unwrap();
        let result = collector::packs(
            &reopened,
            &store,
            Duration::from_secs(7 * 86400),
            crate::node::now_ms() + 9 * 86_400_000,
        )
        .await
        .unwrap();
        assert_eq!(result.deleted, usize::from(!published));
        assert_eq!(reopened.gate().unwrap().protected(&key).unwrap(), published);
        assert_eq!(root.path().join(&key).exists(), published);
    }
}

#[test]
fn unknown_pin_names_and_oversized_or_trailing_bodies_refuse_before_root_registration() {
    for name in [
        "feed-custody/not-a-digest.json",
        "packs-pinned/0001.json",
        "packs-pinned/../1.json",
        "unknown/pin.json",
    ] {
        assert!(kind(name).is_err());
    }
    assert!(refs(b"[]{}").is_err());
    assert!(refs(&vec![b' '; MAX_BYTES + 1]).is_err());
    let pack = PackId::new(0, 0, 1);
    assert!(refs(&serde_json::to_vec(&vec![pack; MAX_REFS + 1]).unwrap()).is_err());
    assert_eq!(
        refs(&serde_json::to_vec(&vec![pack; 300]).unwrap())
            .unwrap()
            .len(),
        300
    );
}
