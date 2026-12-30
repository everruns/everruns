//! Bounded namespace/copy qualification, not a live migration or activation.
//! An old ordinary collector still runs against its original file:// root.
use super::*;
use crate::storage::custody::{collector, command::PreparedCommand};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use futures::TryStreamExt;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_isolated_generation_does_not_depend_on_old_objects_or_stall_the_legacy_collector() {
    let root = tempfile::tempdir().unwrap();
    let old = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let generation = root
        .path()
        .join(".custody-generations")
        .join(uuid::Uuid::new_v4().to_string())
        .join("primary");
    std::fs::create_dir_all(&generation).unwrap();
    let raw = Store::open(url::Url::from_directory_path(&generation).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&generation.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let managed = guarded(&raw, &catalog).unwrap();
    let session = SessionId::new();
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event.clone()], 0).unwrap();
    old.put_pack(pack).await.unwrap();
    let command = crate::state::Command::Import {
        session,
        image: Box::new(crate::state::SessionState {
            generation: 1,
            segments: vec![segment],
            ..Default::default()
        }),
    };
    let mut gate = catalog.gate().unwrap();
    let stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
        .unwrap()
        .framed(&raw, &mut gate, 10, 100, 32 * 1024, 100)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    let objects = LocalObjects::open(&raw).unwrap();
    assert!(
        gate.validate_objects(&objects, &frames, 100).is_err(),
        "an old copy is not a safe implicit fallback in a new storage generation"
    );
    assert_eq!(
        gate.phase(id).unwrap(),
        Some(super::super::catalog::Phase::Prepared)
    );
    drop(gate);
    // Only synthetic immutable data is copied here. A real transition must
    // quiesce its old writers before taking a complete source/closure view.
    let bytes = old
        .inner
        .get(&old.pack_key(segment.pack.unwrap()))
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    managed
        .inner
        .put(&managed.pack_key(segment.pack.unwrap()), bytes.into())
        .await
        .unwrap();
    let mut gate = catalog.gate().unwrap();
    gate.validate_objects(&objects, &frames, 100).unwrap();
    gate.admit_frames(&frames, 11).unwrap();
    drop(gate);
    let mut orphan = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    orphan.add(&[event], 0).unwrap();
    managed.put_pack(orphan).await.unwrap();
    let listed: Vec<_> = old
        .inner
        .list(Some(&old.key("packs")))
        .try_collect()
        .await
        .unwrap();
    assert_eq!(
        listed.len(),
        1,
        "the ordinary legacy prefix never lists new generation objects"
    );
    let now = crate::node::now_ms() + 9 * 86_400_000;
    let window = std::time::Duration::from_secs(7 * 86400);
    assert_eq!(
        collector::packs(&catalog, &raw, window, now)
            .await
            .unwrap()
            .deleted,
        1,
        "new custody must reclaim an actual unrelated orphan, not pin the generation globally"
    );
    assert_eq!(
        old.sweep_packs(window, now).await.unwrap().deleted,
        1,
        "the existing legacy collector must keep making ordinary progress"
    );
    assert!(
        old.inner
            .head(&old.pack_key(segment.pack.unwrap()))
            .await
            .is_err()
    );
    assert_eq!(
        raw.load(session, &[segment], 1, 1).await.unwrap().len(),
        1,
        "removal of the old original cannot break the verified new copy"
    );
    // This does not prove an atomic transition inventory, metadata backup,
    // peer capability negotiation or normal Node activation; those remain gates.
}
