//! State machine unit tests: pieces, compaction ranges, checkpoints.

use super::*;

#[test]
fn protocol_ratchet_checks_the_committed_member_set() {
    use std::collections::BTreeSet;

    let nodes: BTreeMap<NodeId, BasicNode> = [
        (
            1,
            BasicNode {
                addr: "node-1".into(),
            },
        ),
        (
            2,
            BasicNode {
                addr: "node-2".into(),
            },
        ),
    ]
    .into();
    let mut state = ShardState {
        membership: StoredMembership::new(
            None,
            openraft::Membership::new(vec![BTreeSet::from([1, 2])], nodes),
        ),
        ..Default::default()
    };
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 2,
                members: vec![1]
            },
            &mut changes
        ),
        Response::Rejected { .. }
    ));
    assert_eq!(state.active_protocol_version(), 1);
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 2,
                members: vec![1, 2]
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert_eq!(state.active_protocol_version(), 2);
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 2,
                members: vec![1, 2]
            },
            &mut changes
        ),
        Response::Rejected { .. }
    ));
    assert!(changes.is_empty());
}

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
        // Tiers below the cap, then segments of at least half the cap (a
        // run stops when its next one would pass it): no segment grows
        // with the session.
        let full = 2 * i64::from(s.flushed()) / crate::state::SEGMENT_MAX_EVENTS;
        assert!(
            s.segments.len() as i64 <= 20 + full,
            "flush {flush}: {:?}",
            s.segments
        );
        assert!(
            s.segments
                .iter()
                .all(|seg| i64::from(seg.to - seg.from + 1) <= crate::state::SEGMENT_MAX_EVENTS),
            "flush {flush}: {:?}",
            s.segments
        );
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

/// A session bound before #5856, under its definition's FNV key.
fn bound_before_sha_keys(name: &str) -> (SessionState, std::sync::Arc<serde_json::Value>) {
    let definition = definitions::intern(serde_json::json!({"name": name, "model": "m"}));
    let mut s = SessionState {
        definition: definition.clone(),
        ..Default::default()
    };
    s.authority.binding = Some(everruns::hosting::SessionBinding {
        framework: 1,
        behavior: everruns::hosting::AgentBuild::new(
            definitions::legacy_key(&definition),
            crate::hosting::BUILD_ID,
        ),
        harness: None,
        environment: None,
        metadata: serde_json::json!(null),
    });
    (s, definition)
}

fn build_key(s: &SessionState) -> String {
    s.authority.binding.as_ref().unwrap().behavior.agent.clone()
}

fn suspend_for(s: &mut SessionState, reason: &str) {
    let a = &mut s.authority;
    a.suspended = true;
    a.runnable = true;
    a.records
        .insert("suspension".into(), serde_json::json!({ "reason": reason }));
}

/// 2026-12-06: sessions bound before the SHA-256 keys were suspended as
/// `retained_build_unavailable` at their next activation and never ran
/// again. Reading the snapshot re-keys them and lifts that suspension.
#[test]
fn a_snapshot_re_keys_pre_sha_bindings_and_lifts_their_suspension() {
    let stuck = SessionId::new();
    let other_reason = SessionId::new();
    let mut state = ShardState::default();
    let (mut s, definition) = bound_before_sha_keys("stuck");
    suspend_for(&mut s, "retained_build_unavailable");
    state.sessions.insert(stuck, s);
    let (mut s, _) = bound_before_sha_keys("budget");
    suspend_for(&mut s, "budget_exhausted");
    state.sessions.insert(other_reason, s);
    state.share_definitions();

    let mut restored: ShardState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    restored.resolve_definitions();

    let s = &restored.sessions[&stuck];
    assert_eq!(build_key(s), definitions::key(&definition));
    assert!(!s.authority.suspended && s.authority.runnable);
    // What the executor's hosting resolves the build with.
    assert_eq!(
        definitions::lookup(&build_key(s)).as_deref(),
        Some(&*definition)
    );
    // Another reason stays suspended; only the key moves.
    let s = &restored.sessions[&other_reason];
    assert!(s.authority.suspended);
    assert!(!definitions::is_legacy_key(&build_key(s)));
}

/// Only the session's own definition's legacy key is re-keyed: a key that
/// names some other definition is left for Engine to refuse.
#[test]
fn re_keying_never_takes_another_definition() {
    let (mut s, _) = bound_before_sha_keys("mine");
    let foreign = definitions::legacy_key(&serde_json::json!({"name": "theirs"}));
    s.authority.binding.as_mut().unwrap().behavior.agent = foreign.clone();
    suspend_for(&mut s, "retained_build_unavailable");
    assert!(!s.recover_legacy_build_key());
    assert_eq!(build_key(&s), foreign);
    assert!(s.authority.suspended);

    // A current key is not touched either.
    let (mut s, definition) = bound_before_sha_keys("current");
    s.authority.binding.as_mut().unwrap().behavior.agent = definitions::key(&definition);
    assert!(!s.adopt_current_build_key());
}

/// A live shard (no snapshot read since) re-keys at the claim, and an
/// executor that still reports the build missing does not suspend.
#[test]
fn a_claim_or_a_missing_build_suspension_re_keys_a_live_session() {
    let (mut s, definition) = bound_before_sha_keys("claimed");
    s.authority.runnable = true;
    assert!(s.claim("exec", 1, 10_000, 1).is_some());
    assert_eq!(build_key(&s), definitions::key(&definition));

    let (mut s, definition) = bound_before_sha_keys("suspending");
    s.authority.runnable = true;
    let fence = s.claim("exec", 1, 10_000, 1).unwrap()["fence"]
        .as_u64()
        .unwrap();
    // Re-keyed at the claim; put the old key back as an executor that
    // activated before the claim saw it.
    s.authority.binding.as_mut().unwrap().behavior.agent = definitions::legacy_key(&definition);
    let applied = s.write(
        fence,
        crate::authority::WriteOp::Suspend {
            reason: "retained_build_unavailable".into(),
        },
        2,
    );
    assert!(matches!(applied, crate::authority::Applied::Done(..)));
    assert!(!s.authority.suspended);
    assert_eq!(build_key(&s), definitions::key(&definition));
    assert_eq!(
        s.release("exec", fence, 0, false, Vec::new(), 3),
        Some(true)
    );
}
