//! Counterexamples for steering, replay beyond tail retention and atomicity.
use super::*;
use crate::state::SessionState;
use everruns_core::events::{SessionActivatedData, TurnCompletedData};

fn session() -> (SessionId, SessionState) {
    let session = SessionId::new();
    let mut state = SessionState::default();
    state.authority.fence = 7;
    state.authority.holder = Some(Holder {
        name: "executor".into(),
        node: 1,
        fence: 7,
        expires_ms: 10_000,
    });
    (session, state)
}
fn entry(session: SessionId) -> BatchEntry {
    BatchEntry {
        id: EventId::new(),
        request: EventRequest::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: TurnId::new(),
                input_message_id: MessageId::new(),
            },
        ),
    }
}
fn done(applied: Applied) -> (BatchReceipt, Vec<Event>) {
    match applied {
        Applied::Done(value, events) => (serde_json::from_value(value).unwrap(), events),
        _ => panic!("expected committed batch"),
    }
}
fn terminal(session: SessionId, turn: TurnId, duration: u64) -> BatchEntry {
    let data = TurnCompletedData {
        turn_id: turn,
        duration_ms: (duration > 0).then_some(duration),
        ..Default::default()
    };
    let request = EventRequest::new(
        session,
        EventContext {
            turn_id: Some(turn),
            ..Default::default()
        },
        data,
    );
    BatchEntry {
        id: EventId::new(),
        request,
    }
}

#[test]
fn steering_before_commit_cannot_take_a_predicted_sequence_or_poison_the_epoch() {
    let (session, mut state) = session();
    let batch = vec![entry(session), entry(session)];
    let steering = entry(session);
    state.journal(steering.request, steering.id);
    let (_, events) = done(state.append_batch(session, 7, 1, EventId::new(), batch, 1));
    assert_eq!(
        events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        vec![Some(2), Some(3)]
    );
    assert!(matches!(
        state.append_batch(session, 7, 2, EventId::new(), vec![entry(session)], 2),
        Applied::Done(..)
    ));
}

#[test]
fn lost_reply_after_more_than_32_events_and_steering_returns_original_receipt() {
    let (session, mut state) = session();
    let batch_id = EventId::new();
    let batch: Vec<_> = (0..80).map(|_| entry(session)).collect();
    let (first, events) = done(state.append_batch(session, 7, 1, batch_id, batch.clone(), 1));
    assert_eq!(events.len(), 80);
    for _ in 0..48 {
        let event = entry(session);
        state.journal(event.request, event.id);
    }
    let high = state.last_sequence();
    let (replayed, events) = done(state.append_batch(session, 7, 1, batch_id, batch, 20_000));
    assert_eq!(replayed.positions, first.positions);
    assert!(events.is_empty());
    assert_eq!(state.last_sequence(), high);
}

#[test]
fn terminal_conflict_at_end_writes_no_prefix_and_no_receipt() {
    let (session, mut state) = session();
    let turn = TurnId::new();
    let old = terminal(session, turn, 0);
    state.journal(old.request.clone(), old.id);
    let conflicting = terminal(session, turn, 27);
    assert_ne!(
        json!(state.authority.terminal[&turn].data),
        json!(conflicting.request.data)
    );
    let before = serde_json::to_value(&state).unwrap();
    assert!(matches!(
        state.append_batch(
            session,
            7,
            1,
            EventId::new(),
            vec![entry(session), conflicting],
            1
        ),
        Applied::Refused(_)
    ));
    assert_eq!(serde_json::to_value(&state).unwrap(), before);
}

#[test]
fn terminal_replay_returns_existing_position_without_duplicate_events() {
    let (session, mut state) = session();
    let turn = TurnId::new();
    let old = terminal(session, turn, 0);
    let original = state.journal(old.request.clone(), old.id);
    let (receipt, events) = done(state.append_batch(
        session,
        7,
        1,
        EventId::new(),
        vec![entry(session), terminal(session, turn, 0)],
        1,
    ));
    assert_eq!(events.len(), 1);
    assert_eq!(receipt.positions[1].id, original.id);
    assert_eq!(receipt.positions[1].sequence, original.sequence.unwrap());
    assert_eq!(state.last_sequence(), Some(2));
}

#[test]
fn a_superseded_or_modified_batch_can_never_append_again() {
    let (session, mut state) = session();
    let id = EventId::new();
    let first = vec![entry(session)];
    done(state.append_batch(session, 7, 1, id, first.clone(), 1));
    assert!(matches!(
        state.append_batch(session, 7, 1, id, vec![entry(session)], 2),
        Applied::Refused(_)
    ));
    done(state.append_batch(session, 7, 2, EventId::new(), vec![entry(session)], 2));
    let high = state.last_sequence();
    assert!(matches!(
        state.append_batch(session, 7, 1, id, first, 3),
        Applied::Refused(_)
    ));
    assert_eq!(state.last_sequence(), high);
    assert_eq!(
        state
            .authority
            .batch_reply
            .as_ref()
            .unwrap()
            .positions
            .len(),
        1
    );
}

#[test]
fn invalid_scope_and_fence_are_atomic_and_ordinal_gaps_are_refused() {
    let (session, mut state) = session();
    assert!(matches!(
        state.append_batch(session, 6, 1, EventId::new(), vec![entry(session)], 1),
        Applied::Fenced
    ));
    assert!(matches!(
        state.append_batch(session, 7, 2, EventId::new(), vec![entry(session)], 1),
        Applied::Refused(_)
    ));
    assert!(matches!(
        state.append_batch(
            session,
            7,
            1,
            EventId::new(),
            vec![entry(session), entry(SessionId::new())],
            1
        ),
        Applied::Refused(_)
    ));
    assert!(state.events.is_empty());
    assert!(state.authority.batch_reply.is_none());
}

#[test]
fn snapshot_replay_preserves_receipt_while_old_snapshots_default_it_absent() {
    let (session, mut state) = session();
    let id = EventId::new();
    let batch = vec![entry(session)];
    let (first, _) = done(state.append_batch(session, 7, 1, id, batch.clone(), 1));
    let mut restored: SessionState =
        serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    let (again, events) = done(restored.append_batch(session, 7, 1, id, batch, 1));
    assert_eq!(first.positions, again.positions);
    assert!(events.is_empty());
    let mut legacy = serde_json::to_value(&state).unwrap();
    legacy["authority"]
        .as_object_mut()
        .unwrap()
        .remove("batch_reply");
    let restored: SessionState = serde_json::from_value(legacy).unwrap();
    assert!(restored.authority.batch_reply.is_none());
}

#[test]
fn old_readable_range_cannot_authorize_batch_emission() {
    let command = crate::state::Command::AppendBatch {
        session: SessionId::new(),
        fence: 7,
        ordinal: 1,
        batch_id: EventId::new(),
        entries: Vec::new(),
        now_ms: 0,
        blobs: false,
    };
    assert_eq!(command.minimum_write_protocol(), 4);
    assert_eq!(
        crate::state::Command::Chain {
            commands: vec![command]
        }
        .minimum_write_protocol(),
        4
    );
    assert!(!crate::protocol::supports(Some("1-3"), 4));
    assert!(crate::protocol::ensure_supported(3).is_ok());
    assert!(crate::protocol::supports(Some("1-4"), 4));
}

#[test]
fn a_new_epoch_restarts_ordinals_and_old_epochs_cannot_replay_after_replacement() {
    let (session, mut state) = session();
    let id = EventId::new();
    let old = vec![entry(session)];
    done(state.append_batch(session, 7, 1, id, old.clone(), 1));
    state.authority.fence = 8;
    state.authority.holder.as_mut().unwrap().fence = 8;
    let (new, _) = done(state.append_batch(session, 8, 1, EventId::new(), vec![entry(session)], 2));
    assert_eq!(new.ordinal, 1);
    assert!(matches!(
        state.append_batch(session, 7, 1, id, old, 3),
        Applied::Refused(_)
    ));
    assert_eq!(state.last_sequence(), Some(2));
}

#[test]
fn repeated_terminal_in_one_batch_reuses_its_first_position_and_size_is_bounded() {
    let (session, mut state) = session();
    let turn = TurnId::new();
    let (receipt, events) = done(state.append_batch(
        session,
        7,
        1,
        EventId::new(),
        vec![terminal(session, turn, 0), terminal(session, turn, 0)],
        1,
    ));
    assert_eq!(events.len(), 1);
    assert_eq!(receipt.positions[0], receipt.positions[1]);
    let before = serde_json::to_value(&state).unwrap();
    let too_large = (0..=MAX_EVENTS).map(|_| entry(session)).collect();
    assert!(matches!(
        state.append_batch(session, 7, 2, EventId::new(), too_large, 2),
        Applied::Refused(_)
    ));
    assert_eq!(serde_json::to_value(&state).unwrap(), before);
}

#[test]
fn a_large_batch_lost_reply_does_not_duplicate_generation_usage_feed_records() {
    let (session, mut state) = session();
    state.tenant = Some("org-steering".into());
    let mut shard = crate::state::ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    shard.sessions.insert(session, state);
    let mut entries: Vec<_> = (0..80).map(|_| entry(session)).collect();
    let generation: everruns_core::events::LlmGenerationData = serde_json::from_value(json!({
        "output": { "text": "provider answered", "tool_calls": [] },
        "metadata": { "model": "test-provider", "success": true }
    }))
    .unwrap();
    let generation_id = EventId::new();
    entries.push(BatchEntry {
        id: generation_id,
        request: EventRequest::new(session, EventContext::default(), generation),
    });
    let command = crate::state::Command::AppendBatch {
        session,
        fence: 7,
        ordinal: 1,
        batch_id: EventId::new(),
        entries,
        now_ms: 1,
        blobs: false,
    };
    let mut changes = Vec::new();
    assert!(matches!(
        shard.apply(command.clone(), &mut changes),
        crate::state::Response::Value { .. }
    ));
    for _ in 0..40 {
        let unrelated = entry(session);
        assert!(matches!(
            shard.apply(
                crate::state::Command::Append {
                    session,
                    fence: 7,
                    event_id: unrelated.id,
                    request: unrelated.request,
                    expected: None,
                    now_ms: 2,
                    blobs: false
                },
                &mut changes
            ),
            crate::state::Response::Value { .. }
        ));
    }
    let high = shard.sessions[&session].last_sequence();
    changes.clear();
    assert!(matches!(
        shard.apply(command, &mut changes),
        crate::state::Response::Value { .. }
    ));
    assert_eq!(shard.sessions[&session].last_sequence(), high);
    assert!(
        !changes
            .iter()
            .any(|change| matches!(change, crate::state::Change::Event(..)))
    );
    let usage: Vec<_> = shard
        .feed
        .records
        .iter()
        .filter_map(|record| match &record.record {
            everruns_contracts::dataplane::Record::Usage { attempt_id, .. } => Some(attempt_id),
            _ => None,
        })
        .collect();
    assert_eq!(usage, vec![&generation_id.to_string()]);
}

fn map_rich_entry(session: SessionId) -> BatchEntry {
    let mut message = everruns_core::RuntimeMessage::user("map-rich prompt");
    message.controls = Some(serde_json::from_value(json!({"hints": {}})).unwrap());
    let generation: everruns_core::events::LlmGenerationData = serde_json::from_value(json!({
        "messages": [message],
        "output": { "text": "map-rich response", "tool_calls": [] },
        "metadata": { "model": "test-provider", "success": true,
            "request_options": { "provider_options": {}, "metadata": {} } }
    }))
    .unwrap();
    let mut entry = BatchEntry {
        id: EventId::new(),
        request: EventRequest::new(session, EventContext::default(), generation),
    };
    reorder_typed_maps(&mut entry, false);
    entry
}

fn reorder_typed_maps(entry: &mut BatchEntry, reverse: bool) {
    let EventData::LlmGeneration(data) = &mut entry.request.data else {
        panic!("map-rich generation")
    };
    let indices: Vec<_> = if reverse {
        (0..64).rev().collect()
    } else {
        (0..64).collect()
    };
    let values = || {
        indices
            .iter()
            .map(|n| {
                (
                    format!("key-{n:03}"),
                    json!({"nested-b": n, "nested-a": [n, "value"]}),
                )
            })
            .collect::<HashMap<_, _>>()
    };
    let options = data.metadata.request_options.as_mut().unwrap();
    options.provider_options = values();
    options.metadata = indices
        .iter()
        .map(|n| (format!("label-{n:03}"), format!("value-{n}")))
        .collect();
    data.messages[0].metadata = Some(values());
    data.messages[0].controls.as_mut().unwrap().hints = Some(values());
}

#[test]
fn canonical_receipts_survive_actual_hashmap_order_changes_and_reconstructed_replicas() {
    let (session, initial) = session();
    let id = EventId::new();
    let original = map_rich_entry(session);
    let encoded = serde_json::to_vec(&original).unwrap();
    let mut reordered = original.clone();
    // Each reconstruction has independent RandomState hash seeds. Demand a
    // real serialized-byte difference so this is a counterexample to hashing
    // typed serde bytes, rather than a Value-only key-order test.
    for _ in 0..64 {
        reorder_typed_maps(&mut reordered, true);
        if serde_json::to_vec(&reordered).unwrap() != encoded {
            break;
        }
    }
    assert_ne!(serde_json::to_vec(&reordered).unwrap(), encoded);
    assert_eq!(
        serde_json::to_value(&original).unwrap(),
        serde_json::to_value(&reordered).unwrap()
    );
    assert_eq!(
        bounded_encoded_len(&original, MAX_ENCODED_BYTES).unwrap(),
        bounded_encoded_len(&reordered, MAX_ENCODED_BYTES).unwrap()
    );
    let mut first = initial.clone();
    let mut reconstructed: SessionState =
        serde_json::from_slice(&serde_json::to_vec(&initial).unwrap()).unwrap();
    let (a, _) = done(first.append_batch(session, 7, 1, id, vec![original.clone()], 1));
    let (b, _) = done(reconstructed.append_batch(session, 7, 1, id, vec![reordered.clone()], 1));
    assert_eq!(a.fingerprint, b.fingerprint);
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(&reconstructed).unwrap()
    );
    let wire: Vec<BatchEntry> =
        serde_json::from_slice(&serde_json::to_vec(&vec![reordered]).unwrap()).unwrap();
    let (replayed, events) = done(first.append_batch(session, 7, 1, id, wire, 2));
    assert_eq!(a.positions, replayed.positions);
    assert!(events.is_empty());
    let mut changed = original;
    let EventData::LlmGeneration(data) = &mut changed.request.data else {
        unreachable!()
    };
    data.metadata
        .request_options
        .as_mut()
        .unwrap()
        .provider_options
        .insert("changed".into(), json!(true));
    assert!(matches!(
        first.append_batch(session, 7, 1, id, vec![changed], 3),
        Applied::Refused(_)
    ));
}

#[test]
fn terminal_data_identity_rejects_conflicts_without_context_and_mismatched_contexts() {
    for mismatched in [false, true] {
        let (session, mut state) = session();
        let turn = TurnId::new();
        let mut a = terminal(session, turn, 0);
        let mut b = terminal(session, turn, 27);
        a.request.context.turn_id = if mismatched {
            Some(TurnId::new())
        } else {
            None
        };
        b.request.context.turn_id = if mismatched {
            Some(TurnId::new())
        } else {
            None
        };
        let before = serde_json::to_value(&state).unwrap();
        assert!(matches!(
            state.append_batch(session, 7, 1, EventId::new(), vec![entry(session), a, b], 1),
            Applied::Refused(_)
        ));
        assert_eq!(serde_json::to_value(&state).unwrap(), before);
    }
    // Context-less terminals also deduplicate against a previous committed
    // semantic turn; the absent context cannot bypass the terminal index.
    let (session, mut state) = session();
    let turn = TurnId::new();
    let mut first = terminal(session, turn, 0);
    first.request.context.turn_id = None;
    let (a, _) = done(state.append_batch(session, 7, 1, EventId::new(), vec![first.clone()], 1));
    let (b, events) = done(state.append_batch(session, 7, 2, EventId::new(), vec![first], 2));
    assert_eq!(a.positions, b.positions);
    assert!(events.is_empty());
}

#[tokio::test]
async fn transport_retries_keep_offloaded_content_references_and_canonical_receipts_stable() {
    let (session, initial) = session();
    let store = crate::store::Store::open("memory://").unwrap();
    let mut entry = map_rich_entry(session);
    if let EventData::LlmGeneration(data) = &mut entry.request.data {
        data.output.text = Some("large provider output".repeat(8192));
    }
    // Prompt preparation occurs once before the command enters the retrying
    // transport. Retries reuse this fixed digest-bearing request; they do not
    // generate a fresh prompt reference, upload nonce or pack identifier.
    crate::prompt_parts::detach(&store, session, &mut entry.request).await;
    let command = crate::state::Command::AppendBatch {
        session,
        fence: 7,
        ordinal: 1,
        batch_id: EventId::new(),
        entries: vec![entry],
        now_ms: 1,
        blobs: false,
    };
    let retried = serde_json::from_slice(&serde_json::to_vec(&command).unwrap()).unwrap();
    let owners = |_: SessionId| Some("org-canonical".to_owned());
    let offloaded = crate::payload::offload(&store, &owners, command)
        .await
        .unwrap();
    let retried = crate::payload::offload(&store, &owners, retried)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&offloaded).unwrap(),
        serde_json::to_value(&retried).unwrap()
    );
    let mut a = crate::state::ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    let mut b = crate::state::ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    a.sessions.insert(session, initial.clone());
    b.sessions.insert(session, initial);
    assert!(matches!(
        a.apply(offloaded, &mut Vec::new()),
        crate::state::Response::Value { .. }
    ));
    assert!(matches!(
        b.apply(retried.clone(), &mut Vec::new()),
        crate::state::Response::Value { .. }
    ));
    assert_eq!(
        a.sessions[&session]
            .authority
            .batch_reply
            .as_ref()
            .unwrap()
            .fingerprint,
        b.sessions[&session]
            .authority
            .batch_reply
            .as_ref()
            .unwrap()
            .fingerprint
    );
    let high = a.sessions[&session].last_sequence();
    let mut changes = Vec::new();
    assert!(matches!(
        a.apply(retried, &mut changes),
        crate::state::Response::Value { .. }
    ));
    assert_eq!(a.sessions[&session].last_sequence(), high);
    assert!(
        !changes
            .iter()
            .any(|change| matches!(change, crate::state::Change::Event(..)))
    );
}

#[test]
fn oversized_authority_batch_allocates_no_canonical_payload_and_writes_nothing() {
    let (session, mut state) = session();
    let mut oversized = entry(session);
    oversized.request.metadata = Some(Value::String("x".repeat(MAX_ENCODED_BYTES)));
    let before = serde_json::to_value(&state).unwrap();
    let conversions = CANONICAL_VALUE_CONVERSIONS.with(std::cell::Cell::get);
    assert!(
        matches!(state.append_batch(session, 7, 1, EventId::new(), vec![entry(session), oversized], 1), Applied::Refused(reason) if reason.contains("4 MiB"))
    );
    assert_eq!(
        CANONICAL_VALUE_CONVERSIONS.with(std::cell::Cell::get),
        conversions,
        "hard-stop byte counting must precede constructing the full canonical Value"
    );
    assert_eq!(serde_json::to_value(&state).unwrap(), before);
    assert!(state.authority.batch_reply.is_none());
}

#[test]
fn bounded_json_count_includes_utf8_control_escapes_quotes_and_exact_boundaries() {
    let values = [
        json!(["é", "\0", "\\", "\"", "line\nline"]),
        json!({"nested": ["😀", "\t", "\r"]}),
    ];
    for value in values {
        let exact = serde_json::to_vec(&value).unwrap().len();
        assert_eq!(bounded_encoded_len(&value, exact).unwrap(), exact);
        assert!(bounded_encoded_len(&value, exact - 1).is_err());
    }
    let session = SessionId::new();
    let mut exact = entry(session);
    exact.request.metadata = Some(Value::String(String::new()));
    let overhead = bounded_encoded_len(&vec![exact.clone()], MAX_ENCODED_BYTES).unwrap();
    exact.request.metadata = Some(Value::String("x".repeat(MAX_ENCODED_BYTES - overhead)));
    assert_eq!(
        bounded_encoded_len(&vec![exact.clone()], MAX_ENCODED_BYTES).unwrap(),
        MAX_ENCODED_BYTES
    );
    // A NUL adds six encoded bytes, not one; one UTF8 scalar can add four.
    exact.request.metadata.as_mut().unwrap().as_str().unwrap();
    exact.request.metadata = Some(Value::String(format!(
        "{}\0",
        "x".repeat(MAX_ENCODED_BYTES - overhead)
    )));
    assert!(bounded_encoded_len(&vec![exact], MAX_ENCODED_BYTES).is_err());
}
