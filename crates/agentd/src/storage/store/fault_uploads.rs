//! Multipart retry proofs use the actual Store upload path and backend objects.
use super::*;
use crate::storage::store_throttle::Slow;
use object_store::ObjectStoreExt;

fn faulted(spec: &str) -> (Store, Arc<Slow>, Arc<object_store::memory::InMemory>) {
    let backend = Arc::new(object_store::memory::InMemory::new());
    let faults = Arc::new(
        Slow::new(backend.clone(), Duration::ZERO)
            .with_faults(spec)
            .unwrap(),
    );
    let store = Store {
        inner: faults.clone(),
        prefix: Path::from(""),
        cache: None,
        sorted_listing: true,
        archive_encoding: Default::default(),
        native_custody: false,
        #[cfg(unix)]
        native_profile: None,
        local_archives: None,
    };
    (store, faults, backend)
}

#[tokio::test]
async fn a_lost_multipart_completion_keeps_the_object_when_failed_try_is_aborted() {
    let (_, faults, backend) = faulted("complete:shards/9/snapshots/:lost_ack:1");
    let path = Path::from("shards/9/snapshots/direct");
    let mut upload = faults.put_multipart(&path).await.unwrap();
    upload
        .put_part(b"committed before the reply was lost".to_vec().into())
        .await
        .unwrap();
    let error = upload.complete().await.unwrap_err();
    assert!(error.to_string().contains("response lost"));
    upload.abort().await.unwrap();
    assert_eq!(
        backend
            .get(&path)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"committed before the reply was lost"
    );
    assert_eq!(
        faults.remaining_faults(),
        0,
        "completion fault must actually fire"
    );
}

#[tokio::test]
async fn a_failed_part_aborts_without_publishing_an_incomplete_object() {
    let (_, faults, backend) = faulted("part:shards/9/snapshots/:429:1");
    let path = Path::from("shards/9/snapshots/aborted");
    let mut upload = faults.put_multipart(&path).await.unwrap();
    assert!(
        upload
            .put_part(b"uncommitted".to_vec().into())
            .await
            .unwrap_err()
            .to_string()
            .contains("429 SlowDown")
    );
    upload.abort().await.unwrap();
    assert!(
        backend.get(&path).await.is_err(),
        "failed upload published a partial object"
    );
    assert_eq!(faults.remaining_faults(), 0);
    // A fresh upload can still succeed; cleanup never leaves a poisoned handle.
    let mut retry = faults.put_multipart(&path).await.unwrap();
    retry.put_part(b"complete".to_vec().into()).await.unwrap();
    retry.complete().await.unwrap();
    assert_eq!(
        backend
            .get(&path)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"complete"
    );
}

#[tokio::test]
async fn large_snapshot_stream_rewinds_after_creation_part_and_completion_faults() {
    use std::io::{Seek, Write};
    let (store, faults, _) = faulted(concat!(
        "multipart:shards/9/snapshots/:503:1,",
        "part:shards/9/snapshots/:429:1,",
        "complete:shards/9/snapshots/:503:1,",
        "complete:shards/9/snapshots/:429:1,",
        "complete:shards/9/snapshots/:lost_ack:1",
    ));
    // One byte beyond the actual small-snapshot threshold forces the production
    // put_snapshot_file -> put_object_file -> multipart path and two file parts.
    let expected: Vec<u8> = (0..(8 << 20) + 7).map(|n| (n % 251) as u8).collect();
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&expected).unwrap();
    file.rewind().unwrap();
    store
        .put_snapshot_file(9, "upload-proof", 1, 42, crate::node::now_ms(), &file, &[])
        .await
        .unwrap();
    assert_eq!(
        faults.remaining_faults(),
        0,
        "a passing roundtrip cannot skip any configured fault"
    );
    let copies = store.snapshot_copies(9).await.unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].index, 42);
    assert_eq!(
        store.get_snapshot(&copies[0]).await.unwrap().as_ref(),
        expected
    );
}

#[tokio::test]
async fn actual_pack_upload_retries_503_429_and_lost_put_reply_without_changing_ranges() {
    use crate::packs::{PackBuilder, PackId};
    use everruns_core::events::{EventContext, InputMessageData};
    let (store, faults, _) = faulted("put:packs/:503:1,put:packs/:429:1,put:packs/:lost_ack:1");
    let session = SessionId::new();
    let mut event = Event::new(
        session,
        EventContext::empty(),
        InputMessageData::new(everruns_core::RuntimeMessage::user("pack retry identity")),
    );
    event.sequence = Some(1);
    let id = event.id;
    let mut pack = PackBuilder::new(PackId::new(9, 1, 42));
    let segment = pack.add(&[event], 0).unwrap();
    store.put_pack(pack).await.unwrap();
    assert_eq!(faults.remaining_faults(), 0);
    let loaded = store.load(session, &[segment], 1, 1).await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, id);
    assert_eq!(loaded[0].sequence, Some(1));
}
