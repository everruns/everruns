use super::*;

#[test]
fn ref_free_domain_commands_cannot_bypass_the_frozen_producer() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let gate = catalog.gate().unwrap();
    let command = Command::Redefine {
        session: everruns_contracts::typed_id::SessionId::new(),
        definition: serde_json::json!({"nested":{"synthetic":true}}),
    };
    // The former generic capture sees no packs. That is insufficient to
    // authorize an unframed/off-path writer in the managed generation.
    crate::storage::replay_manifest::encode_command(
        &command,
        std::io::sink(),
        crate::storage::replay_manifest::Limits { pages: 1 },
    )
    .unwrap()
    .visit(|_| panic!())
    .unwrap();
    let entry = crate::types::Entry {
        log_id: log(1),
        payload: openraft::EntryPayload::Normal(command),
    };
    assert!(gate.bind_entries(&[entry]).is_err());
    let upkeep = crate::types::Entry {
        log_id: log(1),
        payload: openraft::EntryPayload::Normal(Command::FeedAcked { through: (1, 0) }),
    };
    gate.bind_entries(&[upkeep]).unwrap();
}

fn prepared(gate: &mut Gate, json: &str) -> Intent {
    gate.fixture_prepare(
        Sha256::digest(json.as_bytes()).into(),
        ["packs/synthetic".into()],
        1,
        10,
    )
    .unwrap()
}
fn commands(intent: &Intent, json: &str, bytes: usize, at_ms: i64) -> Vec<Command> {
    let chunks = fragments(json, bytes, 100).unwrap();
    let total = chunks.len() as u32;
    chunks
        .into_iter()
        .enumerate()
        .map(|(seq, data)| Command::Part {
            id: intent.id,
            seq: seq as u32,
            total,
            at_ms,
            data: data.into(),
        })
        .collect()
}
fn log(index: u64) -> LogId {
    LogId::new(openraft::CommittedLeaderId::new(1, 1), index)
}

#[test]
fn exact_frames_are_admitted_once_and_ambiguous_retries_stay_protected() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("custody");
    let catalog = Catalog::create(&path).unwrap().scoped(0, 0);
    let json = "{\"synthetic\":\"🙂é-long\"}";
    let mut gate = catalog.gate().unwrap();
    let intent = prepared(&mut gate, json);
    let frames = commands(&intent, json, 7, 10);
    assert_eq!(
        gate.seal_frames(&intent, json, 7, 10, 100).unwrap() as usize,
        frames.len()
    );
    assert!(!gate.protected("packs/synthetic").unwrap());
    gate.admit_frames(&frames[..1], 11).unwrap();
    assert!(gate.protected("packs/synthetic").unwrap());
    assert!(gate.admit_frames(&frames[..1], 12).is_err());
    assert!(gate.bind_frame(&frames[1], log(5)).is_err());
    gate.bind_frame(&frames[0], log(4)).unwrap();
    gate.bind_frame(&frames[0], log(4)).unwrap();
    assert!(gate.bind_frame(&frames[0], log(5)).is_err());
    drop(gate);
    let mut gate = Catalog::open(&path).unwrap().scoped(0, 0).gate().unwrap();
    assert!(gate.admit_frames(&frames[..1], 13).is_err());
    gate.admit_frames(&frames[1..], 14).unwrap();
    gate.fencing(intent.id, 15).unwrap();
    assert!(gate.protected("packs/synthetic").unwrap());
    assert!(gate.admit_frames(&frames[..1], 16).is_err());
    // An already-enqueued log record may finish/replicate across fencing.
    gate.bind_frame(&frames[0], log(4)).unwrap();
}

#[test]
fn changed_payload_ordinal_time_or_total_rolls_back_whole_batch_admission() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let json = "{\"fixture\":123456789}";
    let intent = prepared(&mut gate, json);
    gate.seal_frames(&intent, json, 7, 10, 100).unwrap();
    let frames = commands(&intent, json, 7, 10);
    for mutation in 0..5 {
        let mut batch = frames.clone();
        let Command::Part {
            id,
            seq,
            total,
            at_ms,
            data,
        } = &mut batch[1]
        else {
            unreachable!()
        };
        match mutation {
            0 => *id = Uuid::new_v4(),
            1 => *seq = 0,
            2 => *total += 1,
            3 => *at_ms += 1,
            _ => data.push('x'),
        }
        assert!(gate.admit_frames(&batch, 11).is_err());
        assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Prepared));
        assert!(!gate.protected("packs/synthetic").unwrap());
    }
    gate.admit_frames(&frames, 12).unwrap();
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Queued));
}

#[test]
fn bounded_framing_never_authorizes_a_partial_or_replaced_source() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let json = "{\"fixture\":\"🙂🙂🙂\"}";
    let intent = prepared(&mut gate, json);
    for (bytes, cap) in [(0, 100), (3, 100), (7, 1), (7, 0)] {
        assert!(gate.seal_frames(&intent, json, bytes, 1, cap).is_err());
    }
    assert!(
        gate.seal_frames(&intent, "{\"different\":true}", 7, 1, 100)
            .is_err()
    );
    gate.seal_frames(&intent, json, 7, 1, 100).unwrap();
    assert!(gate.seal_frames(&intent, json, 7, 1, 100).is_err());
    assert_eq!(gate.expire_prepared(2, 10).unwrap(), 1);
    assert!(
        gate.admit_frames(&commands(&intent, json, 7, 1), 3)
            .is_err()
    );
    let count: i64 = gate
        .db
        .query_row("SELECT count(*) FROM frames", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn a_new_store_or_recovery_epoch_cannot_reuse_old_frame_admission() {
    for change_store in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let catalog = Catalog::create(&root.path().join("custody"))
            .unwrap()
            .scoped(0, 0);
        let mut gate = catalog.gate().unwrap();
        let json = "{\"synthetic\":true}";
        let intent = prepared(&mut gate, json);
        gate.seal_frames(&intent, json, 7, 10, 100).unwrap();
        if change_store {
            gate.db
                .execute(
                    "UPDATE metadata SET store=?1",
                    params![Uuid::new_v4().as_bytes()],
                )
                .unwrap();
        } else {
            gate.db
                .execute("UPDATE metadata SET epoch=epoch+1", [])
                .unwrap();
        }
        assert!(
            gate.admit_frames(&commands(&intent, json, 7, 10), 11)
                .is_err()
        );
        assert!(
            gate.phase(intent.id).is_err(),
            "stale scope cannot read a new identity"
        );
        let stored: i64 = gate
            .db
            .query_row(
                "SELECT phase FROM intents WHERE id=?1",
                params![intent.id.as_bytes()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored, 0,
            "rejected admission leaves the original metadata unchanged"
        );
    }
}

#[test]
fn a_stale_actor_cannot_rebind_an_unsealed_preparation_in_a_new_epoch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("custody");
    let catalog = Catalog::create(&path).unwrap().scoped(0, 0);
    let mut old = catalog.gate().unwrap();
    let json = "{\"synthetic\":true}";
    let stale = prepared(&mut old, json);
    old.db
        .execute("UPDATE metadata SET epoch=epoch+1", [])
        .unwrap();
    assert!(old.seal_frames(&stale, json, 7, 10, 100).is_err());
    assert!(old.fixture_queued(&stale, 10).is_err());
    drop(old);
    assert!(
        catalog.gate().is_err(),
        "old actor cannot silently reconnect to another epoch"
    );
    let current = Catalog::open(&path).unwrap().scoped(0, 0);
    let mut gate = current.gate().unwrap();
    assert!(gate.seal_frames(&stale, json, 7, 10, 100).is_err());
    assert!(gate.fixture_queued(&stale, 10).is_err());
    let fresh = prepared(&mut gate, json);
    gate.seal_frames(&fresh, json, 7, 10, 100).unwrap();
    gate.admit_frames(&commands(&fresh, json, 7, 10), 11)
        .unwrap();
}

#[test]
fn another_shard_or_incarnation_cannot_admit_or_bind_prepared_frames() {
    let root = tempfile::tempdir().unwrap();
    let global = Catalog::create(&root.path().join("custody")).unwrap();
    let producer = global.clone().scoped(2, 3);
    let json = "{\"synthetic\":true}";
    let mut gate = producer.gate().unwrap();
    let intent = prepared(&mut gate, json);
    gate.seal_frames(&intent, json, 7, 10, 100).unwrap();
    let frames = commands(&intent, json, 7, 10);
    drop(gate);
    for (shard, incarnation) in [(1, 3), (2, 4)] {
        let other = global.clone().scoped(shard, incarnation);
        let mut gate = other.gate().unwrap();
        assert!(gate.admit_frames(&frames, 11).is_err());
        assert!(gate.bind_frame(&frames[0], log(4)).is_err());
    }
    let mut gate = producer.gate().unwrap();
    gate.admit_frames(&frames, 12).unwrap();
    gate.bind_frame(&frames[0], log(4)).unwrap();
    drop(gate);
    assert!(
        global.gate().unwrap().protected("packs/synthetic").unwrap(),
        "global GC must still see another stream's ownership"
    );
}

#[test]
fn a_duplicate_inside_one_wal_record_is_rejected_atomically() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let json = "{\"synthetic\":true}";
    let intent = prepared(&mut gate, json);
    gate.seal_frames(&intent, json, 64, 10, 100).unwrap();
    let frames = commands(&intent, json, 64, 10);
    gate.admit_frames(&frames, 11).unwrap();
    let entry = crate::types::Entry {
        log_id: log(4),
        payload: openraft::EntryPayload::Normal(Command::Batch {
            commands: vec![frames[0].clone(), frames[0].clone()],
        }),
    };
    assert!(gate.bind_entries(&[entry]).is_err());
    // The first assignment was rolled back too, rather than leaving a ghost
    // log binding from the rejected append batch.
    gate.bind_frame(&frames[0], log(5)).unwrap();
    assert!(gate.bind_frame(&frames[0], log(4)).is_err());
}

#[test]
fn an_actor_cannot_fence_another_streams_inflight_command() {
    let root = tempfile::tempdir().unwrap();
    let global = Catalog::create(&root.path().join("custody")).unwrap();
    let own = global.clone().scoped(2, 3);
    let mut gate = own.gate().unwrap();
    let json = "{\"synthetic\":true}";
    let intent = prepared(&mut gate, json);
    gate.seal_frames(&intent, json, 64, 10, 100).unwrap();
    gate.admit_frames(&commands(&intent, json, 64, 10), 11)
        .unwrap();
    drop(gate);
    let other = global.scoped(3, 3);
    assert!(other.gate().unwrap().fencing(intent.id, 12).is_err());
    let mut gate = own.gate().unwrap();
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Queued));
    gate.fencing(intent.id, 13).unwrap();
}
