use super::*;
use crate::packs::PackId;
use crate::state::{Assembly, Command, SessionState};
use crate::storage::custody::{catalog::Catalog, command::PreparedCommand};
use crate::store::{SegRef, Store};
use everruns_contracts::typed_id::SessionId;

fn log(index: u64) -> crate::types::LogId {
    openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index)
}

#[test]
fn natural_checkpoint_encoding_captures_large_typed_closure_and_exact_multipart_parent() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(2, 3);
    let store = Store::open("memory:///snapshot-capture").unwrap();
    let mut gate = catalog.gate().unwrap();
    let hidden = PackId::new(2, 3, 1);
    let command = Command::Import {
        session: SessionId::new(),
        image: Box::new(SessionState {
            generation: 1,
            segments: vec![SegRef {
                pack: Some(hidden),
                ..Default::default()
            }],
            ..Default::default()
        }),
    };
    let stream = PreparedCommand::encode(&command, 4, 100, 1 << 20, 100)
        .unwrap()
        .framed(&store, &mut gate, 10, 100, 17, 1000)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    assert!(frames.len() > 2);
    gate.admit_frames(&frames[..2], 11).unwrap();
    let mut assembly = Assembly::default();
    for (n, frame) in frames[..2].iter().enumerate() {
        let Command::Part {
            data, total, at_ms, ..
        } = frame
        else {
            panic!()
        };
        assembly.total = *total;
        assembly.at_ms = *at_ms;
        assembly.next += 1;
        assembly.data.push_str(data);
        gate.bind_frame(frame, log(n as u64 + 1)).unwrap();
    }
    let mut state = ShardState {
        incarnation: 3,
        last_applied: Some(log(20)),
        ..Default::default()
    };
    state.parts.insert(id, assembly);
    let packs: Vec<_> = (0..300)
        .map(|n| PackId {
            shard: 2,
            inc: 3,
            writer: 1,
            stamp: n,
        })
        .collect();
    let session = SessionId::new();
    state.sessions.insert(
        session,
        SessionState {
            segments: packs
                .iter()
                .map(|pack| SegRef {
                    pack: Some(*pack),
                    ..Default::default()
                })
                .chain([SegRef::legacy(1, 2, 7)])
                .collect(),
            ..Default::default()
        },
    );
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: Default::default(),
        snapshot_id: "captured".into(),
    };
    let captured = write(
        &gate,
        2,
        &root.path().join("captured"),
        &meta,
        &state,
        1000,
        10,
    )
    .unwrap();
    assert_eq!(captured.parents, BTreeSet::from([id]));
    assert_eq!(captured.legacy.len(), 1);
    let mut named = BTreeSet::new();
    captured
        .packs
        .visit(|pack| {
            named.insert(pack);
            Ok(())
        })
        .unwrap();
    assert_eq!(named, packs.iter().copied().collect());
    assert!(
        !named.contains(&hidden),
        "opaque parent's separate durable closure must be retained too"
    );
    assert!(
        gate.protected(
            &crate::storage::custody::relative(&store, &store.pack_key(hidden)).unwrap()
        )
        .unwrap()
    );
    let plain = root.path().join("plain");
    let machine =
        crate::sm::StateMachine::open(&plain, crate::sm::Shared::new(store.clone(), 2)).unwrap();
    // The ordinary encoder writes the same sealed file with the same body;
    // capture does not change default format, field order, header or checksum.
    drop(machine);
    crate::sm::write_snapshot_using(&plain, &meta, |output| {
        serde_json::to_writer(output, &state).map_err(std::io::Error::other)
    })
    .unwrap();
    assert_eq!(
        std::fs::read(plain.join("current.snap")).unwrap(),
        std::fs::read(root.path().join("captured/current.snap")).unwrap()
    );
    let reopened = crate::sm::Shared::new(store, 2);
    crate::sm::StateMachine::open(root.path().join("captured"), reopened.clone()).unwrap();
    assert_eq!(reopened.state.read().sessions[&session].segments.len(), 301);
    assert_eq!(reopened.state.read().parts[&id].data, state.parts[&id].data);
    let mut corrupt = state.clone();
    corrupt.parts.get_mut(&id).unwrap().data.push('x');
    assert!(
        write(
            &gate,
            2,
            &root.path().join("rejected"),
            &meta,
            &corrupt,
            1000,
            10
        )
        .is_err()
    );
    assert!(!root.path().join("rejected/current.snap").exists());
    let other = catalog.scoped(2, 4);
    drop(gate);
    assert!(
        write(
            &other.gate().unwrap(),
            2,
            &root.path().join("wrong-scope"),
            &meta,
            &state,
            1000,
            10
        )
        .is_err()
    );
}

#[test]
fn unknown_legacy_assembly_is_not_empty_and_default_capture_stays_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut state = ShardState::default();
    state.parts.insert(
        uuid::Uuid::new_v4(),
        Assembly {
            at_ms: 1,
            total: 2,
            next: 1,
            data: "unknown legacy prefix".into(),
        },
    );
    let meta = crate::sm::Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: "unknown".into(),
    };
    assert!(
        write(
            &catalog.gate().unwrap(),
            0,
            &root.path().join("snapshot"),
            &meta,
            &state,
            10,
            10
        )
        .is_err()
    );
    assert!(replay_manifest::encode_state(&state, std::io::sink(), Limits { pages: 10 }).is_err());
    assert!(
        replay_manifest::capture::encode_witnessed(
            &state,
            std::io::sink(),
            Limits { pages: 10 },
            0,
            &[[0; 32]]
        )
        .is_err()
    );
    // A failed traversal does not leak a TLS capture into the next operation.
    replay_manifest::encode_command(
        &Command::FeedAcked { through: (0, 0) },
        std::io::sink(),
        Limits { pages: 10 },
    )
    .unwrap();
    let legacy: ShardState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(
        legacy.parts.values().next().unwrap().data,
        "unknown legacy prefix"
    );
}
