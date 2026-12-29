use super::*;
use crate::packs::PackId;
use crate::state::SessionState;
use crate::store::SegRef;
use everruns_contracts::typed_id::SessionId;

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
    let catalog = super::super::catalog::Catalog::create(&parent.path().join("custody")).unwrap();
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
                &store
                    .segment_key(session, SegRef::legacy(1, 2, 7))
                    .to_string()
            )
            .unwrap()
    );
    gate.queued(&intent, 2).unwrap();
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
            assert!(gate.protected(&key.to_string()).unwrap());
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
    let catalog = super::super::catalog::Catalog::create(&parent.path().join("custody")).unwrap();
    let store = Store::open("memory:///qualified-producer").unwrap();
    let mut gate = catalog.gate().unwrap();
    let captured = PreparedCommand::encode(&command, 1, 10, 1024, 10).unwrap();
    assert!(captured.register(&store, &mut gate, 1, 1).is_err());
    assert_eq!(gate.expire_prepared(i64::MAX, 100).unwrap(), 0);
}
