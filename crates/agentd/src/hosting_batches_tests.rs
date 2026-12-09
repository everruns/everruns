//! Real Raft-backed ports: compatibility, committed receipts and sink order.
use super::*;
use crate::authority::Holder;
use crate::node::NodeConfig;
use crate::store::Store;
use everruns_core::event_emitter::EventEmitter;
use everruns_core::events::{EventContext, EventData, SessionActivatedData, TurnCompletedData};
use everruns_core::host::{EventSink, EventSinkError, HostEventEmitter};
use std::collections::BTreeMap;

#[derive(Default)]
struct Sink(parking_lot::Mutex<Vec<Event>>);
impl EventSink for Sink {
    fn try_send(&self, event: Event) -> std::result::Result<(), EventSinkError> {
        self.0.lock().push(event);
        Ok(())
    }
}

async fn fixture(protocol: u32) -> (tempfile::TempDir, Arc<Node>, Ports) {
    let dir = tempfile::tempdir().expect("data directory");
    let node = Node::start(
        NodeConfig {
            shard: 0,
            node_id: 1,
            members: BTreeMap::from([(1, "127.0.0.1:1".to_owned())]),
            data_dir: dir.path().to_path_buf(),
            store: Store::open("memory://").expect("store"),
            memory_budget: 1 << 30,
            memory_limit: 0,
            raft_port_offset: 0,
            unload_idle: None,
            max_turns_per_node: 64,
            pressure_turns: 1024,
            snapshot_every: 100_000,
            keep_log: 256,
            executors: Default::default(),
            control_plane: None,
            services: Default::default(),
        },
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .expect("node");
    node.bootstrap().await.expect("bootstrap");
    tokio::time::timeout(Duration::from_secs(10), async {
        while !node.is_leader() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("leader");

    for protocol in 2..=protocol {
        node.finalize_protocol(protocol).await.unwrap();
    }
    let session = SessionId::new();
    let mut state = SessionState::default();
    state.authority.fence = 7;
    state.authority.holder = Some(Holder {
        name: "exec".into(),
        node: 1,
        fence: 7,
        expires_ms: now_ms() + 60_000,
    });
    node.shared.state.write().sessions.insert(session, state);
    let inner = node.hosting.inner.clone();
    let epoch = Epoch {
        poke: Arc::new(actors::Poke::new(
            actors::Seen::of(&SessionState::default()),
        )),
        claimed_wake_at: None,
        riding: parking_lot::Mutex::new(Vec::new()),
        deltas: deltas::sink(inner.clone(), session, 7),
        fence: 7,
        actor_fence: RwLock::new(ActorFence::new(session, "exec", 7)),
        hand_off: Arc::new(AtomicBool::new(false)),
        stored: parking_lot::Mutex::new(None),
        pipe: Pipe::start(inner.clone(), session),
    };
    let ports = Ports {
        inner,
        session,
        epoch: Some(Arc::new(epoch)),
    };
    (dir, node, ports)
}

#[tokio::test(flavor = "multi_thread")]
async fn real_ports_publish_only_committed_events_and_ratchet_before_using_batch_wire() {
    let (_dir, node, ports) = fixture(3).await;
    let session = ports.session;
    let activated = || {
        EventRequest::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: MessageId::new(),
            },
        )
    };
    // Moving compatibility into its own inline path must retain whole-input
    // validation: an invalid suffix cannot publish the otherwise valid prefix.
    let mut foreign = activated();
    foreign.session_id = SessionId::new();
    assert!(
        ports
            .append_committed_batch(vec![activated(), foreign], true)
            .await
            .is_err()
    );
    let delta = EventRequest::new(
        session,
        EventContext::default(),
        everruns_core::events::OutputMessageDeltaData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            message_id: MessageId::new(),
            delta: "live".into(),
            accumulated: "live".into(),
            phase: None,
        },
    );
    assert!(matches!(
        ports
            .append_committed_batch(vec![activated(), delta], true)
            .await,
        Err(EventLogError::InvalidAppend { .. })
    ));
    assert!(
        node.shared.state.read().sessions[&session]
            .events
            .is_empty()
    );
    assert!(ports.epoch().unwrap().pipe.failure().is_none());

    // Advertise/read v4 while the committed format remains3: awaited
    // compatibility appends work and never emit an AppendBatch command.
    let old = ports
        .append_committed_batch(vec![activated(), activated()], true)
        .await
        .unwrap();
    assert_eq!(
        old.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );
    assert!(
        node.shared.state.read().sessions[&session]
            .authority
            .batch_reply
            .is_none()
    );
    let refused = node
        .propose(Command::AppendBatch {
            session,
            fence: 7,
            ordinal: 1,
            batch_id: EventId::new(),
            entries: vec![BatchEntry {
                id: EventId::new(),
                request: activated(),
            }],
            now_ms: now_ms(),
            blobs: false,
        })
        .await;
    assert!(
        refused.is_err(),
        "leader independently rejects a future-format command"
    );
    node.finalize_protocol(4).await.unwrap();

    let sink = Arc::new(Sink::default());
    let emitter = HostEventEmitter::new(Arc::new(ports.clone()), sink.clone());
    emitter.enable_committed_batches();
    let provisional = emitter.emit(activated()).await.unwrap();
    assert!(provisional.sequence.is_none());
    assert!(sink.0.lock().is_empty());
    assert_eq!(
        node.shared.state.read().sessions[&session].last_sequence(),
        Some(2)
    );
    // An unrelated authority append steals the number old ports guessed.
    let steering = activated();
    node.propose(Command::Append {
        session,
        fence: 7,
        event_id: EventId::new(),
        request: steering,
        expected: None,
        now_ms: now_ms(),
        blobs: false,
    })
    .await
    .unwrap();
    let turn = everruns_contracts::typed_id::TurnId::new();
    emitter
        .emit(EventRequest::new(
            session,
            EventContext {
                turn_id: Some(turn),
                ..Default::default()
            },
            TurnCompletedData {
                turn_id: turn,
                ..Default::default()
            },
        ))
        .await
        .unwrap();
    let seen = sink.0.lock().clone();
    assert_eq!(
        seen.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        vec![Some(4), Some(5)]
    );
    let archived = {
        let shared = node.shared.state.read();
        let committed = &shared.sessions[&session];
        for event in &seen {
            assert!(
                committed
                    .events
                    .iter()
                    .any(|stored| stored.id == event.id && stored.sequence == event.sequence)
            );
        }
        assert_eq!(
            committed
                .authority
                .batch_reply
                .as_ref()
                .unwrap()
                .positions
                .len(),
            2
        );
        assert!(ports.epoch().unwrap().pipe.failure().is_none());
        committed.events.clone()
    };
    let segment = node
        .shared
        .store
        .put_segment(session, &archived, 0)
        .await
        .unwrap();
    {
        let mut state = node.shared.state.write();
        let stored = state.sessions.get_mut(&session).unwrap();
        stored.segments.push(segment);
        stored.offloaded = 5;
        stored.events.clear();
    }
    let replay = EventRequest::new(
        session,
        EventContext {
            turn_id: Some(turn),
            ..Default::default()
        },
        TurnCompletedData {
            turn_id: turn,
            ..Default::default()
        },
    );
    let read_back = ports
        .append_committed_batch(vec![activated(), replay], true)
        .await
        .unwrap();
    assert_eq!(
        read_back
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![Some(6), Some(5)]
    );
    assert_eq!(
        read_back[1].id, seen[1].id,
        "matching terminal is loaded by its original archived position"
    );
    node.raft.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_a_queued_batch_waiter_does_not_reuse_its_inflight_ordinal() {
    let (_dir, node, ports) = fixture(4).await;
    let session = ports.session;
    let pause = Arc::new(BatchPause::default());
    *ports.epoch().unwrap().pipe.pause_batch.lock() = Some(pause.clone());
    let request = || {
        EventRequest::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: MessageId::new(),
            },
        )
    };
    let first_ports = ports.clone();
    let first_request = request();
    let first = tokio::spawn(async move {
        first_ports
            .append_committed_batch(vec![first_request], true)
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), pause.queued.notified())
        .await
        .unwrap();
    // The actual Pipe owns the queued command and has not submitted it yet.
    // Aborting the caller used to drop its batch lock while that command lived.
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    // A caller canceled while waiting for admission must create no owned
    // background task and no authority write of its own.
    let mut canceled_queued = Box::pin(ports.append_committed_batch(vec![request()], true));
    assert!(futures::poll!(&mut canceled_queued).is_pending());
    drop(canceled_queued);
    let second_ports = ports.clone();
    let second_request = request();
    let second = tokio::spawn(async move {
        second_ports
            .append_committed_batch(vec![second_request], true)
            .await
    });
    // Assert serialization directly, without a timing-dependent sleep.
    // The second caller has not spawned another detached owner while queued.
    assert!(ports.epoch().unwrap().pipe.batch.try_lock().is_err());
    assert!(
        node.shared.state.read().sessions[&session]
            .authority
            .batch_reply
            .is_none()
    );
    pause.resume.notify_one();
    let committed = tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(committed[0].sequence, Some(2));
    {
        let state = node.shared.state.read();
        let receipt = state.sessions[&session]
            .authority
            .batch_reply
            .as_ref()
            .unwrap();
        assert_eq!(receipt.ordinal, 2);
        assert_eq!(state.sessions[&session].events.len(), 2);
        assert!(ports.epoch().unwrap().pipe.failure().is_none());
    }
    node.raft.shutdown().await.unwrap();
}

#[test]
fn prepared_adapter_chunks_are_bounded_by_encoded_bytes_and_event_count() {
    let session = SessionId::new();
    let make = |rows: usize| {
        let mut request = EventRequest::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: MessageId::new(),
            },
        );
        // Every string is below the payload offload threshold. Structured
        // inline metadata therefore consumes the real prepared JSON budget.
        request.metadata = Some(serde_json::to_value(vec!["x".repeat(1024); rows]).unwrap());
        ReadyEntry::new(
            BatchEntry {
                id: EventId::new(),
                request,
            },
            false,
        )
        .unwrap()
    };
    let mut chunk = BatchChunk::new();
    assert!(chunk.push(make(2200)).is_none());
    let next = chunk
        .push(make(2200))
        .expect("second prepared event crosses 4 MiB");
    assert_eq!(chunk.entries.len(), 1);
    assert_eq!(
        bounded_encoded_len(&chunk.entries, MAX_ENCODED_BYTES).unwrap(),
        chunk.bytes
    );
    let mut following = BatchChunk::new();
    assert!(following.push(next).is_none());
    assert_eq!(following.entries.len(), 1);
    assert!(following.bytes <= MAX_ENCODED_BYTES);
    let mut count_limited = BatchChunk::new();
    for _ in 0..MAX_EVENTS {
        assert!(count_limited.push(make(0)).is_none());
    }
    assert!(count_limited.push(make(0)).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn large_prompt_and_output_still_succeed_via_offload_before_the_batch_byte_budget() {
    let (_dir, node, ports) = fixture(4).await;
    let mut oversized = EventRequest::new(
        ports.session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    oversized.metadata = Some(serde_json::to_value(vec!["inline".repeat(170); 4200]).unwrap());
    let error = ports
        .append_committed_batch(vec![oversized], true)
        .await
        .unwrap_err();
    assert!(matches!(error, EventLogError::InvalidAppend { detail } if detail.contains("4 MiB")));
    {
        let state = node.shared.state.read();
        assert!(state.sessions[&ports.session].events.is_empty());
        assert!(
            state.sessions[&ports.session]
                .authority
                .batch_reply
                .is_none()
        );
        assert!(ports.epoch().unwrap().pipe.failure().is_none());
    }
    let bytes = 8 << 20;
    let generation = everruns_core::events::LlmGenerationData::success(
        vec![everruns_core::RuntimeMessage::user("p".repeat(bytes))],
        vec![],
        Some("o".repeat(bytes)),
        vec![],
        "model".into(),
        Some("provider".into()),
        None,
        Some(10),
        None,
    );
    let committed = ports
        .append_committed_batch(
            vec![EventRequest::new(
                ports.session,
                EventContext::default(),
                generation,
            )],
            true,
        )
        .await
        .unwrap();
    assert_eq!(committed.len(), 1);
    let EventData::LlmGeneration(generation) = &committed[0].data else {
        panic!("generation")
    };
    assert_eq!(generation.output.text.as_ref().unwrap().len(), bytes);
    assert!(
        generation.request.is_some(),
        "large prompt remains available by part digest"
    );
    assert!(generation.messages.is_empty());
    {
        let state = node.shared.state.read();
        let stored = &state.sessions[&ports.session];
        assert!(stored.blobs);
        assert_eq!(stored.authority.batch_reply.as_ref().unwrap().ordinal, 1);
        assert!(crate::payload::encoded_len(&stored.events[0]) < MAX_ENCODED_BYTES);
    }
    node.raft.shutdown().await.unwrap();
}
