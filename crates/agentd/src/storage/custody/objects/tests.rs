use super::*;
use crate::packs::{PackBuilder, PackId};
use crate::state::Command;
use crate::storage::custody::{
    catalog::{Catalog, Phase},
    command::PreparedCommand,
};
use crate::store::SegRef;
use everruns_contracts::typed_id::SessionId;

fn local(root: &std::path::Path) -> Store {
    Store::open(url::Url::from_directory_path(root).unwrap().as_str()).unwrap()
}

#[tokio::test]
async fn missing_referent_never_admits_and_failed_validation_does_not_erase_uncertainty() {
    let root = tempfile::tempdir().unwrap();
    let store = local(root.path());
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let objects = LocalObjects::open(&store).unwrap();
    let session = SessionId::new();
    let seg = SegRef::legacy(1, 2, 0);
    let mut gate = catalog.gate().unwrap();
    let stream = PreparedCommand::encode(&Command::Stored { session, seg }, 2, 10, 4096, 10)
        .unwrap()
        .framed(&store, &mut gate, 1, 10, 4096, 10)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    assert!(gate.validate_objects(&objects, &frames, 10).is_err());
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Prepared));
    // The command is not sent. Materializing both immutable segment objects
    // makes it eligible for validation, but still does not enqueue anything.
    for key in [
        store.segment_key(session, seg),
        store.messages_key(session, seg),
    ] {
        let key = super::super::relative(&store, &key).unwrap();
        store.put_object(&key, b"[]".to_vec()).await.unwrap();
    }
    assert!(gate.validate_objects(&objects, &frames, 1).is_err());
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Prepared));
    gate.validate_objects(&objects, &frames, 2).unwrap();
    gate.admit_frames(&frames, 2).unwrap();
    let key = super::super::relative(&store, &store.segment_key(session, seg)).unwrap();
    // Even disappearance caused by an excluded/nonparticipating old writer
    // must not let a subsequent failed retry discharge earlier ambiguity.
    std::fs::remove_file(root.path().join(&key)).unwrap();
    assert!(gate.validate_objects(&objects, &frames, 2).is_err());
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Queued));
    assert!(gate.protected(&key).unwrap());
}

#[tokio::test]
async fn physical_unlink_rechecks_exact_candidate_and_durable_admission_under_one_gate() {
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let root = tempfile::tempdir().unwrap();
    let store = local(root.path());
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let session = SessionId::new();
    let event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    let mut pack = PackBuilder::new(PackId::new(0, 0, 1));
    let seg = pack.add(&[event], 0).unwrap();
    store.put_pack(pack).await.unwrap();
    let key = super::super::relative(&store, &store.pack_key(seg.pack.unwrap())).unwrap();
    let objects = LocalObjects::open(&store).unwrap();
    let mut gate = catalog.gate().unwrap();
    let old = objects.durable(&key).unwrap();
    let stream = PreparedCommand::encode(&Command::Stored { session, seg }, 2, 10, 4096, 10)
        .unwrap()
        .framed(&store, &mut gate, 1, 10, 4096, 10)
        .unwrap();
    let frames: Vec<_> = stream.collect();
    gate.validate_objects(&objects, &frames, 10).unwrap();
    gate.admit_frames(&frames, 2).unwrap();
    assert!(!objects.unlink(&gate, &key, old).unwrap());
    assert!(root.path().join(&key).exists());
    drop(gate);
    let reopened = Catalog::open(&root.path().join("custody")).unwrap();
    assert!(
        !objects
            .unlink(&reopened.gate().unwrap(), &key, old)
            .unwrap()
    );
    // A separate known-orphan physical fixture proves this fence does not
    // turn all data into permanent pins. Candidate eligibility is external.
    let orphan = "packs/0/i0/1-999.pack";
    store
        .put_object(orphan, b"synthetic orphan".to_vec())
        .await
        .unwrap();
    let stale = objects.durable(orphan).unwrap();
    store
        .put_object(orphan, b"replacement has a different size".to_vec())
        .await
        .unwrap();
    let gate = reopened.gate().unwrap();
    assert!(objects.unlink(&gate, orphan, stale).is_err());
    let current = objects.durable(orphan).unwrap();
    assert!(objects.unlink(&gate, orphan, current).unwrap());
    assert!(!root.path().join(orphan).exists());
}

#[test]
fn paths_cannot_escape_through_symlinks_or_noncanonical_keys() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let store = local(root.path());
    let objects = LocalObjects::open(&store).unwrap();
    std::fs::write(outside.path().join("payload"), b"not a referent").unwrap();
    symlink(outside.path(), root.path().join("link")).unwrap();
    symlink(
        outside.path().join("payload"),
        root.path().join("file-link"),
    )
    .unwrap();
    for key in [
        "link/payload",
        "file-link",
        "../payload",
        "/payload",
        "",
        "link//payload",
    ] {
        assert!(objects.durable(key).is_err());
    }
    assert!(LocalObjects::open(&Store::open("memory:///not-local").unwrap()).is_err());
}
