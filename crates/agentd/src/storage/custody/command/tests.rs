use super::*;
use crate::packs::PackId;
use crate::state::SessionState;
use crate::store::SegRef;
use everruns_contracts::typed_id::SessionId;
use std::os::unix::fs::DirBuilderExt;

#[test]
fn actual_producer_encoding_registers_large_mixed_closure_and_preserves_wire_bytes() {
    let session = SessionId::new();
    let command = Command::Import {
        session,
        image: Box::new(SessionState {
            segments: (0..300)
                .map(|n| SegRef::legacy(n * 2 + 1, n * 2 + 2, 7))
                .chain(std::iter::once(SegRef {
                    pack: Some(PackId {
                        shard: 1,
                        inc: 2,
                        writer: 3,
                        stamp: 4,
                    }),
                    ..Default::default()
                }))
                .collect(),
            ..Default::default()
        }),
    };
    let captured = PreparedCommand::encode(&command, 4, 400, 1 << 20, 100).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let catalog = super::super::catalog::Catalog::create(&parent.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let store = Store::open("memory:///qualified-producer").unwrap();
    let mut gate = catalog.gate().unwrap();
    let (intent, json) = captured.register(&store, &mut gate, 1, 1000).unwrap();
    assert_eq!(json, serde_json::to_string(&command).unwrap());
    assert_eq!(
        gate.phase(intent.id).unwrap(),
        Some(super::super::catalog::Phase::Prepared)
    );
    // Data protection begins only after actual admission validation.
    assert!(
        !gate
            .protected(
                &super::super::relative(
                    &store,
                    &store.segment_key(session, SegRef::legacy(1, 2, 7))
                )
                .unwrap()
            )
            .unwrap()
    );
    gate.fixture_queued(&intent, 2).unwrap();
    for seg in match &command {
        Command::Import { image, .. } => &image.segments,
        _ => unreachable!(),
    } {
        let keys = if let Some(pack) = seg.pack {
            vec![store.pack_key(pack)]
        } else {
            vec![
                store.segment_key(session, *seg),
                store.messages_key(session, *seg),
            ]
        };
        for key in keys {
            assert!(
                gate.protected(&super::super::relative(&store, &key).unwrap())
                    .unwrap()
            );
        }
    }
}

#[test]
fn input_or_spool_budget_failure_cannot_leave_a_partial_root() {
    let command = Command::Stored {
        session: SessionId::new(),
        seg: SegRef::legacy(1, 2, 0),
    };
    assert!(PreparedCommand::encode(&command, 1, 10, 1, 10).is_err());
    assert!(PreparedCommand::encode(&command, 1, 0, 1024, 10).is_err());
    let parent = tempfile::tempdir().unwrap();
    let catalog = super::super::catalog::Catalog::create(&parent.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let store = Store::open("memory:///qualified-producer").unwrap();
    let mut gate = catalog.gate().unwrap();
    let captured = PreparedCommand::encode(&command, 1, 10, 1024, 10).unwrap();
    assert!(captured.register(&store, &mut gate, 1, 1).is_err());
    assert_eq!(gate.expire_prepared(i64::MAX, 100).unwrap(), 0);
}

#[test]
fn durable_metadata_uses_logical_keys_after_primary_root_relocation() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let source_store = Store::open(
        url::Url::from_directory_path(source.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let destination_store = Store::open(
        url::Url::from_directory_path(destination.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let session = SessionId::new();
    let segment = SegRef::legacy(1, 2, 7);
    let command = Command::Stored {
        session,
        seg: segment,
    };
    let original = source.path().join("custody");
    let copy = destination.path().join("custody");
    let catalog = super::super::catalog::Catalog::create(&original)
        .unwrap()
        .scoped(0, 0);
    {
        let mut gate = catalog.gate().unwrap();
        let (intent, _) = PreparedCommand::encode(&command, 1, 10, 1024, 10)
            .unwrap()
            .register(&source_store, &mut gate, 1, 10)
            .unwrap();
        gate.fixture_queued(&intent, 2).unwrap();
    }
    // Quiesced metadata-copy fixture, not an off-host backup/restore claim.
    std::fs::create_dir(&copy).unwrap();
    std::fs::create_dir(copy.join("dispatch")).unwrap();
    std::fs::create_dir(copy.join("actors")).unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(copy.join("publications-v1"))
        .unwrap();
    for name in ["catalog.db", "gate"] {
        std::fs::copy(original.join(name), copy.join(name)).unwrap();
    }
    let restored = super::super::catalog::Catalog::open(&copy).unwrap();
    let gate = restored.gate().unwrap();
    for (old, new) in [
        source_store.segment_key(session, segment),
        source_store.messages_key(session, segment),
    ]
    .into_iter()
    .zip([
        destination_store.segment_key(session, segment),
        destination_store.messages_key(session, segment),
    ]) {
        assert_ne!(old, new);
        let old = super::super::relative(&source_store, &old).unwrap();
        let new = super::super::relative(&destination_store, &new).unwrap();
        assert_eq!(old, new);
        assert!(gate.protected(&new).unwrap());
    }
    assert!(
        super::super::relative(
            &source_store,
            &destination_store.pack_key(PackId {
                shard: 0,
                inc: 0,
                writer: 0,
                stamp: 0
            })
        )
        .is_err()
    );
    assert!(super::super::relative(&source_store, &source_store.key("")).is_err());
}

#[test]
fn actual_captured_producer_streams_only_source_bound_utf8_frames() {
    let parent = tempfile::tempdir().unwrap();
    let catalog = super::super::catalog::Catalog::create(&parent.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let store = Store::open("memory:///framed-producer").unwrap();
    let command = Command::Import {
        session: SessionId::new(),
        image: Box::new(SessionState {
            generation: 1,
            definition: std::sync::Arc::new(serde_json::json!({"synthetic":"🙂é🙂"})),
            ..Default::default()
        }),
    };
    let mut gate = catalog.gate().unwrap();
    let mut stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
        .unwrap()
        .framed(&store, &mut gate, 7, 100, 7, 1000)
        .unwrap();
    let mut text = String::new();
    for frame in &mut stream {
        gate.admit_frames(std::slice::from_ref(&frame), 8).unwrap();
        let Command::Part { data, .. } = frame else {
            unreachable!()
        };
        assert!(data.len() <= 7);
        text.push_str(&data);
    }
    assert_eq!(text, serde_json::to_string(&command).unwrap());
    assert_eq!(
        gate.phase(stream.intent.id).unwrap(),
        Some(super::super::catalog::Phase::Queued)
    );
}
