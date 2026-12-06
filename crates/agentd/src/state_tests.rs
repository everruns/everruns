//! State machine unit tests: pieces, compaction ranges, checkpoints.

use super::*;

#[test]
fn definition_snapshot_preserves_distinct_values_and_reads_legacy_keys() {
    let first = SessionId::new();
    let second = SessionId::new();
    let mut state = ShardState::default();
    for (session, name) in [(first, "a"), (second, "b")] {
        let record = SessionState {
            definition: definitions::intern(serde_json::json!({"name": name})),
            ..Default::default()
        };
        state.sessions.insert(session, record);
    }
    state.share_definitions();
    assert_eq!(state.definitions.len(), 2);
    let previous_key = state.sessions[&first].definition_ref.clone().unwrap();
    let value = state.definitions.remove(&previous_key).unwrap();
    let json = serde_json::to_vec(&value).unwrap();
    let hash = json.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    let legacy_key = format!("{hash:016x}-{}", json.len());
    state.definitions.insert(legacy_key.clone(), value);
    state.sessions.get_mut(&first).unwrap().definition_ref = Some(legacy_key);

    let mut restored: ShardState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    restored.resolve_definitions();
    assert_eq!(
        *restored.sessions[&first].definition,
        serde_json::json!({"name": "a"})
    );
    assert_eq!(
        *restored.sessions[&second].definition,
        serde_json::json!({"name": "b"})
    );
}

#[test]
fn forgiving_a_lost_epoch_wakes_the_session() {
    let session = SessionId::new();
    let mut state = ShardState::default();
    let mut entry = SessionState::default();
    entry.authority.fence = 1;
    entry.authority.attempts = 1;
    entry.authority.holder = Some(crate::authority::Holder {
        name: "exec".into(),
        node: 1,
        fence: 1,
        expires_ms: 10,
    });
    state.sessions.insert(session, entry);
    let command = Command::Progress {
        session,
        holder: "exec".into(),
        fence: 1,
        now_ms: 11,
        forgive: true,
    };
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(command.clone(), &mut changes),
        Response::Ok
    ));
    assert!(matches!(changes.as_slice(), [Change::Session(id)] if *id == session));
    assert!(state.sessions[&session].authority.runnable);
    assert!(state.sessions[&session].authority.holder.is_none());

    changes.clear();
    assert!(matches!(
        state.apply(command, &mut changes),
        Response::Fenced
    ));
    assert!(
        changes.is_empty(),
        "a duplicate forgiveness does not wake again"
    );
}

#[test]
fn a_part_carries_its_proposal_time() {
    let part = Command::Part {
        id: uuid::Uuid::new_v4(),
        seq: 0,
        total: 1,
        at_ms: 42,
        data: String::new(),
    };
    assert_eq!(part.time(), Some(42));
}

#[test]
fn platform_state_with_only_push_charging_or_servers_survives_json() {
    let roundtrip = |session: SessionState| {
        let json = serde_json::to_value(&session).unwrap();
        assert!(json.get("platform").is_some(), "{json}");
        serde_json::from_value::<SessionState>(json).unwrap()
    };
    let mut push = SessionState::default();
    push.platform
        .task_push_configs
        .insert("task".into(), Vec::new());
    assert!(
        roundtrip(push)
            .platform
            .task_push_configs
            .contains_key("task")
    );

    let mut charging = SessionState::default();
    charging
        .platform
        .charging
        .insert("message".into(), "schedule".into());
    assert_eq!(roundtrip(charging).platform.charging["message"], "schedule");

    let mut servers = SessionState::default();
    servers
        .platform
        .servers
        .insert("files".into(), "https://control.example".into());
    assert_eq!(
        roundtrip(servers).platform.servers["files"],
        "https://control.example"
    );
}

#[test]
fn a_command_in_pieces_applies_once_whole() {
    let create = Command::RegisterShard {
        shard: 9,
        members: vec![(1, "x".repeat(5000))],
    };
    let json = serde_json::to_string(&create).unwrap();
    let id = uuid::Uuid::new_v4();
    let pieces: Vec<String> = json
        .as_bytes()
        .chunks(1000)
        .map(|c| String::from_utf8(c.to_vec()).unwrap())
        .collect();
    let total = pieces.len() as u32;
    let mut state = ShardState::default();
    let mut changes = Vec::new();
    for (seq, data) in pieces.iter().enumerate() {
        let response = state.apply(
            Command::Part {
                id,
                seq: seq as u32,
                total,
                at_ms: 1,
                data: data.clone(),
            },
            &mut changes,
        );
        if seq + 1 < total as usize {
            assert!(matches!(response, Response::Ok));
            assert!(!state.shards.contains_key(&9));
        } else {
            assert!(matches!(response, Response::Ok), "{response:?}");
        }
    }
    assert!(state.shards.contains_key(&9));
    assert!(state.parts.is_empty());

    // A piece out of order drops the assembly; a stale one is collected.
    let stale = uuid::Uuid::new_v4();
    let part = |id, seq, at_ms| Command::Part {
        id,
        seq,
        total: 3,
        at_ms,
        data: String::new(),
    };
    state.apply(part(stale, 0, 1), &mut changes);
    assert!(matches!(
        state.apply(part(id, 1, 1), &mut changes),
        Response::Rejected { .. }
    ));
    state.apply(part(id, 0, 1 + PART_TTL_MS), &mut changes);
    assert_eq!(state.parts.keys().collect::<Vec<_>>(), vec![&id]);
}

/// Commands travel as internally tagged JSON (Raft entries, proposals);
/// every shape must survive the round trip.
#[test]
fn compaction_keeps_tiers_whatever_the_flush_sizes() {
    use crate::store::SegRef;
    let mut s = SessionState::default();
    // Flushes of 11 to 77 events (a turn or a busy tail); compact
    // whenever 16 segments pile up.
    let mut writes: i64 = 0;
    let mut rng: u64 = 7;
    for flush in 0..6000 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let n = 11 * (1 + (rng >> 33) % 7) as i32;
        let from = s.flushed() + 1;
        s.record(SegRef::legacy(from, from + n - 1, 0));
        writes += i64::from(n);
        if s.segments.len() >= 16
            && let Some((from, to)) = s.compaction_range()
        {
            writes += i64::from(to - from + 1);
            s.record(SegRef::legacy(from, to, 0));
        }
        assert!(s.segments.len() <= 20, "flush {flush}: {:?}", s.segments);
        // Contiguous from 1; the first segment is the first flush.
        assert_eq!(s.segments[0].from, 1);
        assert!(s.segments[0].to <= 77);
        assert!(s.segments.windows(2).all(|w| w[1].from == w[0].to + 1));
    }
    // Each event rewritten a handful of times, not once per compaction.
    let events = i64::from(s.flushed());
    assert!(writes < events * 10, "wrote {writes} for {events} events");
    // A segment that matches no run, or starts nowhere recorded, is ignored.
    let before = s.segments.clone();
    s.record(SegRef::legacy(7, s.flushed(), 0));
    s.record(SegRef::legacy(1, 5, 0));
    assert_eq!(s.segments, before);
}

#[test]
fn register_shard_round_trips() {
    let command = Command::RegisterShard {
        shard: 3,
        members: vec![(1, "127.0.0.1:7301".into()), (4, "127.0.0.1:7304".into())],
    };
    let json = serde_json::to_string(&command).unwrap();
    let back: Command = serde_json::from_str(&json).unwrap();
    assert!(matches!(back, Command::RegisterShard { shard: 3, members } if members.len() == 2));
}

/// A session keeps its newest checkpoint per model, written only under
/// the current epoch.
#[test]
fn checkpoints_keep_the_newest_per_model() {
    let session = SessionId::new();
    let mut shard = ShardState::default();
    let mut state = SessionState::default();
    state.authority.fence = 7;
    state.authority.holder = Some(crate::authority::Holder {
        name: "h".into(),
        node: 1,
        fence: 7,
        expires_ms: 1,
    });
    shard.sessions.insert(session, state);
    let checkpoint = |model: &str, at: i64| Checkpoint {
        id: uuid::Uuid::new_v4(),
        source_sequence: at,
        provider_type: "llmsim".into(),
        model: model.into(),
        format_version: 1,
        payload: everruns_core::CompactionCheckpointPayload::Summary {
            text: format!("up to {at}"),
        },
    };
    let mut apply = |fence, c| {
        let command = Command::Write {
            session,
            fence,
            change: crate::authority::WriteOp::Checkpoint { checkpoint: c },
            now_ms: 0,
        };
        let command: Command =
            serde_json::from_str(&serde_json::to_string(&command).unwrap()).unwrap();
        match shard.apply(command, &mut Vec::new()) {
            Response::Value { value } => Some(value.as_bool().unwrap()),
            Response::Fenced => None,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(apply(7, checkpoint("a", 10)), Some(true));
    assert_eq!(apply(7, checkpoint("a", 5)), Some(false));
    assert_eq!(apply(7, checkpoint("b", 3)), Some(true));
    assert_eq!(apply(7, checkpoint("a", 20)), Some(true));
    assert_eq!(apply(6, checkpoint("a", 30)), None);
    let kept = &shard.sessions[&session].checkpoints;
    assert_eq!(kept.len(), 2);
    assert_eq!(
        kept.iter()
            .find(|c| c.model == "a")
            .unwrap()
            .source_sequence,
        20
    );
}

#[test]
fn a_revert_takes_a_session_back_and_fences_its_epoch() {
    let id = SessionId::new();
    let mut state = ShardState::default();
    let mut now = SessionState {
        tenant: Some("org".into()),
        generation: 4,
        ..Default::default()
    };
    now.authority.fence = 9;
    now.authority.holder = Some(crate::authority::Holder {
        name: "exec".into(),
        node: 1,
        fence: 9,
        expires_ms: i64::MAX,
    });
    state.sessions.insert(id, now);
    let mut then = SessionState {
        generation: 2,
        created_ms: 5,
        ..Default::default()
    };
    then.authority.fence = 3;
    let revert = |branch| Command::Revert {
        session: id,
        image: Box::new(then.clone()),
        branch,
        now_ms: 1,
    };
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(revert(11), &mut changes),
        Response::Ok
    ));
    let s = &state.sessions[&id];
    assert_eq!(s.created_ms, 5, "the image's history");
    assert_eq!((s.generation, s.branch), (4, 11), "this copy's generation");
    assert_eq!(s.authority.fence, 10, "past every epoch handed out");
    assert!(s.authority.holder.is_none());
    assert_eq!(s.tenant.as_deref(), Some("org"));
    assert!(matches!(
        state.apply(revert(11), &mut changes),
        Response::Duplicate
    ));
    state.sessions.get_mut(&id).unwrap().placement = Placement::Frozen;
    assert!(matches!(
        state.apply(revert(12), &mut changes),
        Response::Rejected { .. }
    ));
}
