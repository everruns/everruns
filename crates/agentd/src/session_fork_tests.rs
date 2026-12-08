//! Fork contracts run against real Engine reducers and AES-GCM sealing.
use super::*;
use everruns_contracts::dataplane::SecretSource;
use everruns_core::events::{
    EventContext, InputMessageData, OutputMessageCompletedData, ToolCompletedData,
    TurnCompletedData, TurnSealedData, TurnStartedData,
};

fn at(mut event: Event, sequence: i32) -> Event {
    event.sequence = Some(sequence);
    event
}

fn metadata() -> Metadata {
    let definition = json!({"name":"forkable","model":{"spec":{"provider":"test","model":"echo"}}});
    Metadata {
        version: SourceVersion {
            revision: 7,
            ..Default::default()
        },
        head: 4,
        agent: "forkable".into(),
        binding: everruns::hosting::SessionBinding {
            framework: 1,
            behavior: crate::hosting::build_for(&definition, crate::hosting::BUILD_ID),
            harness: None,
            environment: None,
            metadata: Value::Null,
        },
        definition,
        configuration: Default::default(),
        tenant: "group-a".into(),
        labels: BTreeMap::from([
            ("team".into(), "group-a".into()),
            (crate::install::AGENT_LABEL.into(), "forkable".into()),
        ]),
        agent_ref: None,
        memory: Vec::new(),
        servers: Default::default(),
        owner: None,
        record: Default::default(),
    }
}

#[test]
fn message_cut_includes_end_of_turn_but_no_dangling_tool_protocol() {
    let parent = SessionId::new();
    let turn_id = TurnId::new();
    let mut ask = RuntimeMessage::user("inspect the attached file");
    ask.content
        .push(ContentPart::image_url("https://example.com/image.png"));
    ask.content.push(ContentPart::file(
        everruns_contracts::typed_id::FileId::new(),
    ));
    let mut call = RuntimeMessage::assistant("");
    call.content = vec![ContentPart::tool_call(
        "tool-1",
        "read_file",
        json!({"path":"/example"}),
    )];
    let answer = RuntimeMessage::assistant("read it");
    let later = RuntimeMessage::user("later input");
    let started: TurnStartedData = serde_json::from_value(json!({
        "turn_id":turn_id,"input_message_id":ask.id,"input_content":null
    }))
    .unwrap();
    let events = [
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                InputMessageData::new(ask.clone()),
            ),
            1,
        ),
        at(Event::new(parent, EventContext::empty(), started), 1),
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                OutputMessageCompletedData::new(call.clone()),
            ),
            2,
        ),
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                ToolCompletedData::success(
                    "tool-1".into(),
                    "read_file".into(),
                    vec![ContentPart::text("file bytes")],
                    Some(10),
                ),
            ),
            3,
        ),
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                OutputMessageCompletedData::new(answer),
            ),
            4,
        ),
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                TurnCompletedData {
                    turn_id,
                    ..Default::default()
                },
            ),
            5,
        ),
        at(
            Event::new(
                parent,
                EventContext {
                    turn_id: Some(turn_id),
                    ..EventContext::empty()
                },
                InputMessageData::new(later),
            ),
            6,
        ),
    ];
    // A tool-call-only assistant message is also a valid cut anchor.
    for anchor in [ask.id, call.id] {
        let mut history = History::new(Some(anchor), 6);
        for page in events.chunks(2) {
            for event in page {
                history.push(event).unwrap();
            }
        }
        let (messages, cut) = history.finish().unwrap();
        assert_eq!(cut, 5);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content.len(), 3);
        assert!(
            messages
                .iter()
                .flat_map(|message| &message.content)
                .all(|part| matches!(
                    part,
                    ContentPart::Text(_)
                        | ContentPart::Image(_)
                        | ContentPart::ImageFile(_)
                        | ContentPart::File(_)
                ))
        );
        assert_eq!(messages[1].content, vec![ContentPart::text("read it")]);
    }
    let mut unknown = History::new(Some(MessageId::new()), 6);
    for event in &events {
        unknown.push(event).unwrap();
    }
    assert_eq!(unknown.finish().unwrap_err().0, StatusCode::NOT_FOUND);
}

#[test]
fn unfinished_cut_discards_later_messages_and_never_queues_seeded_inputs() {
    let parent = SessionId::new();
    let ask = RuntimeMessage::user("keep this");
    let mut history = History::new(Some(ask.id), 2);
    history
        .push(&at(
            Event::new(parent, EventContext::empty(), InputMessageData::new(ask)),
            1,
        ))
        .unwrap();
    history
        .push(&at(
            Event::new(
                parent,
                EventContext::empty(),
                InputMessageData::new(RuntimeMessage::user("do not keep this")),
            ),
            2,
        ))
        .unwrap();
    let (messages, cut) = history.finish().unwrap();
    assert_eq!((messages.len(), cut), (1, 1));
    let child = SessionId::new();
    let image = image(
        metadata(),
        child,
        Snapshot {
            messages: messages,
            files: BTreeMap::new(),
            values: BTreeMap::new(),
            secrets: BTreeMap::new(),
            receipt: json!({"request_hash":"a".repeat(64)}),
        },
        100,
    )
    .unwrap();
    assert!(image.authority.pending_inputs.is_empty());
    assert!(!image.authority.runnable);
    assert!(image.authority.holder.is_none());
    assert!(image.platform.tasks.is_empty());
    assert!(image.platform.schedules.is_empty());
    assert!(image.platform.task_push_configs.is_empty());
    let ids: std::collections::HashSet<_> = image.events.iter().map(|event| event.id).collect();
    assert_eq!(
        ids.len(),
        image.events.len(),
        "different seed commands must not reuse event ids"
    );
}

#[test]
fn child_secrets_are_resealed_with_real_session_bound_aad() {
    let key = seal::random_key();
    let parent = SessionId::new();
    let child = SessionId::new();
    let original = seal::seal_session_secret(
        &key,
        "key-1",
        "group-a",
        &parent.to_string(),
        "TOKEN",
        "secret-value",
    )
    .unwrap();
    let old = original.clone();
    let mut stored = BTreeMap::from([("TOKEN".into(), original)]);
    stored.insert(
        everruns_contracts::session_sandbox::SESSION_SANDBOX_SECRET_NAME.into(),
        "sandbox state stays behind".into(),
    );
    let copied = reseal_session_secrets(&key, "key-1", "group-a", parent, child, stored).unwrap();
    assert_eq!(copied.len(), 1);
    assert_ne!(copied["TOKEN"], old);
    assert_eq!(
        seal::open_session_secret(
            &key,
            "key-1",
            "group-a",
            &child.to_string(),
            "TOKEN",
            &copied["TOKEN"]
        )
        .unwrap(),
        "secret-value"
    );
    assert!(
        seal::open_session_secret(
            &key,
            "key-1",
            "group-a",
            &parent.to_string(),
            "TOKEN",
            &copied["TOKEN"]
        )
        .is_err()
    );
    assert!(
        seal::open_session_secret(
            &key,
            "key-1",
            "group-b",
            &child.to_string(),
            "TOKEN",
            &copied["TOKEN"]
        )
        .is_err()
    );
    assert!(
        reseal_session_secrets(
            &key,
            "key-1",
            "group-a",
            parent,
            child,
            BTreeMap::from([("TOKEN".into(), copied["TOKEN"].clone())])
        )
        .is_err(),
        "a child ciphertext cannot masquerade as the parent's"
    );
}

#[test]
fn scoped_provider_bindings_rebind_secrets_without_changing_source_policy() {
    let key = seal::random_key();
    let parent = SessionId::new();
    let child = SessionId::new();
    let secret_id = crate::install::scoped(
        "OPENAI_API_KEY",
        &crate::install::session_scope(&parent.to_string()),
    );
    let connection_id = crate::install::scoped(
        "llm:openai",
        &crate::install::session_scope(&parent.to_string()),
    );
    for source in [
        SecretSource::Stored,
        SecretSource::Env,
        SecretSource::Resolve,
    ] {
        let secret = seal::seal_with_source(
            &key,
            "key-1",
            "group-a",
            &secret_id,
            4,
            seal::SecretPlaintext {
                bytes: b"provider source",
                source,
            },
            seal::random_nonce(),
        )
        .unwrap();
        let connection = Connection {
            connection_id: connection_id.clone(),
            kind: crate::providers::KIND.into(),
            settings: json!({"provider_key":"openai","provider_type":"openai"}),
            token_secret_id: secret_id.clone(),
            refresh_owner: Default::default(),
        };
        let changes = credential_changes(
            &key,
            "key-1",
            "group-a",
            parent,
            child,
            vec![secret.clone()],
            vec![connection],
        )
        .unwrap();
        let copied: SealedSecret = serde_json::from_value(changes[0].clone()).unwrap();
        let binding: Connection = serde_json::from_value(changes[1].clone()).unwrap();
        assert_eq!(
            copied.secret_id,
            scoped_name(&secret_id, parent, child).unwrap()
        );
        assert_eq!(copied.source, source);
        assert_ne!(copied.ciphertext, secret.ciphertext);
        assert_eq!(
            seal::unseal(&key, "group-a", &copied).unwrap(),
            b"provider source"
        );
        assert_eq!(binding.token_secret_id, copied.secret_id);
        assert!(binding.connection_id.ends_with(&format!(
            "@{}",
            crate::install::session_scope(&child.to_string())
        )));
        let mut forged = copied;
        forged.secret_id = secret_id.clone();
        assert!(seal::unseal(&key, "group-a", &forged).is_err());
    }
}

#[test]
fn complete_child_keeps_blob_references_labels_values_and_no_parent_receipts() {
    let child = SessionId::new();
    let file = crate::files::Entry {
        dir: false,
        encoding: "base64".into(),
        content: crate::files::Content::Blob {
            sha256: "a".repeat(64),
        },
        size: crate::files::FILE_MAX,
        readonly: true,
        version: 0,
        created_ms: 0,
        updated_ms: 0,
    };
    let mut meta = metadata();
    meta.configuration.instructions = Some(Some("session instruction".into()));
    meta.record.title = Some("parent title".into());
    meta.record.goal = Some("parent goal".into());
    meta.record.revision = 9;
    let mut image = image(meta, child, Snapshot { messages: vec![RuntimeMessage::user("earlier")], files: BTreeMap::from([("/large.bin".into(), file)]), values: BTreeMap::from([("value".into(), "copied".into())]), secrets: BTreeMap::new(), receipt: json!({"request_hash":"a".repeat(64),"credentials":[{"ciphertext":"temporary copy"}]}) }, 100)
    .unwrap();
    assert!(image.importing);
    assert_eq!(image.record.title.as_deref(), Some("parent title"));
    assert_eq!(image.record.goal.as_deref(), Some("parent goal"));
    assert_eq!(image.record.revision, 0);
    assert_eq!(image.tenant.as_deref(), Some("group-a"));
    assert_eq!(image.labels[crate::install::AGENT_LABEL], "forkable");
    assert_eq!(
        image.files.entries["/large.bin"].size,
        crate::files::FILE_MAX
    );
    assert!(image.files.entries["/large.bin"].readonly);
    assert!(matches!(
        image.files.entries["/large.bin"].content,
        crate::files::Content::Blob { .. }
    ));
    assert_eq!(image.authority.values["value"], "copied");
    assert_eq!(
        image.authority.configuration()["instructions"],
        "session instruction"
    );
    assert!(image.authority.terminal.is_empty());
    assert!(image.authority.finished.is_empty());
    assert!(image.authority.detached.is_empty());
    assert!(matches!(
        ready(&mut image, &"b".repeat(64)),
        Response::Rejected { .. }
    ));
    assert!(image.importing);
    image.placement = Placement::Prepared;
    assert!(matches!(
        ready(&mut image, &"a".repeat(64)),
        Response::Frozen
    ));
    image.placement = Placement::Live;
    assert!(matches!(ready(&mut image, &"a".repeat(64)), Response::Ok));
    assert!(!image.importing);
    assert!(
        image.authority.records[RECEIPT]
            .get("credentials")
            .is_none()
    );
    assert!(matches!(
        ready(&mut image, &"a".repeat(64)),
        Response::Duplicate
    ));
}

#[test]
fn image_size_is_bounded_before_import_and_protocol_emission_is_gated() {
    let child = SessionId::new();
    let large = BTreeMap::from([("oversized".into(), "x".repeat(IMAGE_BYTES))]);
    assert_eq!(
        image(
            metadata(),
            child,
            Snapshot {
                messages: Vec::new(),
                files: BTreeMap::new(),
                values: large,
                secrets: BTreeMap::new(),
                receipt: Value::Null
            },
            100
        )
        .unwrap_err()
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        Command::FinishFork {
            session: child,
            request_hash: "a".repeat(64)
        }
        .minimum_write_protocol(),
        4
    );
}

#[test]
fn import_never_replaces_a_normal_legacy_child_or_a_later_fork_state() {
    let child = SessionId::new();
    let parent = SessionId::new();
    let record = json!({"request":{"parent":parent,"child":child},"tenant":"group-a","request_hash":"a".repeat(64)});
    let image = image(
        metadata(),
        child,
        Snapshot {
            messages: Vec::new(),
            files: BTreeMap::new(),
            values: BTreeMap::new(),
            secrets: BTreeMap::new(),
            receipt: record,
        },
        100,
    )
    .unwrap();
    assert!(import_guard(child, &image, None, false).is_none());
    assert!(
        matches!(
            import_guard(child, &image, Some(&SessionState::default()), false),
            Some(Response::Rejected { .. })
        ),
        "generation zero must not weaken empty-child precondition"
    );
    assert!(matches!(
        import_guard(child, &image, None, true),
        Some(Response::Rejected { .. })
    ));
    let mut later = image.clone();
    later
        .authority
        .values
        .insert("new".into(), "child's own state".into());
    assert!(matches!(
        import_guard(child, &image, Some(&later), false),
        Some(Response::Duplicate)
    ));
    assert_eq!(later.authority.values["new"], "child's own state");
}

#[test]
fn a_lost_credential_copy_reply_never_overwrites_a_later_operator_edit() {
    let key = seal::random_key();
    let parent = SessionId::new();
    let child = SessionId::new();
    let name = crate::install::scoped(
        "API_KEY",
        &crate::install::session_scope(&parent.to_string()),
    );
    let secret = seal::seal_with_source(
        &key,
        "key-1",
        "group-a",
        &name,
        1,
        seal::SecretPlaintext {
            bytes: b"secret-value",
            source: SecretSource::Stored,
        },
        seal::random_nonce(),
    )
    .unwrap();
    let connection = Connection {
        connection_id: crate::install::scoped(
            "llm:test",
            &crate::install::session_scope(&parent.to_string()),
        ),
        kind: crate::providers::KIND.into(),
        settings: json!({"provider_key":"test"}),
        token_secret_id: name,
        refresh_owner: Default::default(),
    };
    let changes = credential_changes(
        &key,
        "key-1",
        "group-a",
        parent,
        child,
        vec![secret],
        vec![connection],
    )
    .unwrap();
    let mut config = crate::control::OrgConfig {
        data_key: Some(crate::control::WrappedKey {
            data_key_id: "key-1".into(),
            wrapped: seal::wrap_data_key(&key, "group-a", "key-1", &key, seal::random_nonce())
                .unwrap(),
        }),
        ..Default::default()
    };
    assert!(matches!(
        copy_credentials(&mut config, child, &"a".repeat(64), changes.clone()),
        Response::Ok
    ));
    let id = crate::install::scoped(
        "llm:test",
        &crate::install::session_scope(&child.to_string()),
    );
    config.connections.get_mut(&id).unwrap().settings = json!({"operator":"new binding"});
    let version = config.applied_version;
    assert!(matches!(
        copy_credentials(&mut config, child, &"a".repeat(64), changes.clone()),
        Response::Duplicate
    ));
    assert_eq!(
        config.connections[&id].settings,
        json!({"operator":"new binding"})
    );
    assert_eq!(config.applied_version, version);
    assert!(matches!(
        copy_credentials(&mut config, child, &"b".repeat(64), changes),
        Response::Rejected { .. }
    ));
}

#[test]
fn credential_copy_validates_all_targets_before_storing_any_secret() {
    let key = seal::random_key();
    let child = SessionId::new();
    let name = crate::install::scoped("key", &crate::install::session_scope(&child.to_string()));
    let secret = seal::seal_with_source(
        &key,
        "key-1",
        "group-a",
        &name,
        1,
        seal::SecretPlaintext {
            bytes: b"value",
            source: SecretSource::Stored,
        },
        seal::random_nonce(),
    )
    .unwrap();
    let bad = Connection {
        connection_id: "outside-session-scope".into(),
        kind: crate::providers::KIND.into(),
        settings: Value::Null,
        token_secret_id: name,
        refresh_owner: Default::default(),
    };
    let mut config = crate::control::OrgConfig {
        data_key: Some(crate::control::WrappedKey {
            data_key_id: "key-1".into(),
            wrapped: String::new(),
        }),
        ..Default::default()
    };
    let before = serde_json::to_value(&config).unwrap();
    let response = copy_credentials(
        &mut config,
        child,
        &"a".repeat(64),
        vec![
            ConfigChange::Secret(secret).to_value(),
            ConfigChange::Connection(bad).to_value(),
        ],
    );
    assert!(matches!(response, Response::Rejected { .. }));
    assert_eq!(
        serde_json::to_value(config).unwrap(),
        before,
        "a rejected suffix must not leave a prefix secret stored"
    );
}

#[test]
fn a_selected_sealed_turn_stops_before_the_next_successful_turn() {
    let parent = SessionId::new();
    let selected = RuntimeMessage::user("selected sealed turn");
    let turn = TurnId::new();
    let later_turn = TurnId::new();
    let started: TurnStartedData = serde_json::from_value(json!({
        "turn_id":turn,"input_message_id":selected.id,"input_content":null
    }))
    .unwrap();
    let events = [
        at(
            Event::new(
                parent,
                EventContext::empty(),
                InputMessageData::new(selected.clone()),
            ),
            1,
        ),
        at(Event::new(parent, EventContext::empty(), started), 2),
        // A terminal event from another turn is not the selected cut.
        at(
            Event::new(
                parent,
                EventContext::empty(),
                TurnCompletedData {
                    turn_id: later_turn,
                    ..Default::default()
                },
            ),
            3,
        ),
        at(
            Event::new(
                parent,
                EventContext::empty(),
                TurnSealedData {
                    turn_id: turn,
                    reason: "budget".into(),
                    detail: None,
                    iterations: None,
                    usage: None,
                },
            ),
            4,
        ),
        at(
            Event::new(
                parent,
                EventContext::empty(),
                InputMessageData::new(RuntimeMessage::user("next turn must stay outside the fork")),
            ),
            5,
        ),
        at(
            Event::new(
                parent,
                EventContext::empty(),
                OutputMessageCompletedData::new(RuntimeMessage::assistant(
                    "later successful answer",
                )),
            ),
            6,
        ),
        at(
            Event::new(
                parent,
                EventContext::empty(),
                TurnCompletedData {
                    turn_id: later_turn,
                    ..Default::default()
                },
            ),
            7,
        ),
    ];
    let mut history = History::new(Some(selected.id), 7);
    for event in &events {
        history.push(event).unwrap();
    }
    let (messages, cut) = history.finish().unwrap();
    assert_eq!(cut, 4);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, selected.content);
}

#[test]
fn a_finished_fork_keeps_child_activity_through_real_move_commands_and_restart() {
    use crate::state::ShardState;
    let parent = SessionId::new();
    let child = SessionId::new();
    let request_hash = "a".repeat(64);
    let receipt = json!({"request":{"parent":parent,"child":child},"tenant":"group-a",
        "request_hash":request_hash});
    let original = image(
        metadata(),
        child,
        Snapshot {
            messages: Vec::new(),
            files: BTreeMap::new(),
            values: BTreeMap::new(),
            secrets: BTreeMap::new(),
            receipt,
        },
        100,
    )
    .unwrap();
    let mut source = ShardState {
        active_protocol_version: PROTOCOL,
        ..Default::default()
    };
    let mut target = ShardState {
        active_protocol_version: PROTOCOL,
        ..Default::default()
    };
    let mut changes = Vec::new();
    for command in [
        Command::ImportFork {
            session: child,
            image: Box::new(original.clone()),
        },
        Command::Activate {
            session: child,
            generation: 1,
        },
        Command::FinishFork {
            session: child,
            request_hash: request_hash.clone(),
        },
    ] {
        assert_eq!(
            command.minimum_write_protocol(),
            if matches!(command, Command::Activate { .. }) {
                1
            } else {
                4
            }
        );
        assert!(matches!(source.apply(command, &mut changes), Response::Ok));
    }
    assert!(matches!(
        source.apply(
            Command::Files {
                session: child,
                fence: None,
                op_id: "child-activity".into(),
                changes: vec![crate::files::Change::Mkdir {
                    path: "/child-activity".into()
                }],
                now_ms: 101
            },
            &mut changes
        ),
        Response::Value { .. }
    ));
    assert!(matches!(
        source.apply(
            Command::Freeze {
                session: child,
                to: Some(2)
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert!(matches!(
        source.apply(
            Command::Revoke {
                session: child,
                now_ms: 102
            },
            &mut changes
        ),
        Response::Ok
    ));
    let mut moving = crate::sm::move_image(&source.sessions[&child]);
    moving.generation = 2;
    assert!(!moving.importing);
    assert!(moving.authority.records.contains_key(RECEIPT));
    assert!(matches!(
        target.apply(
            Command::Import {
                session: child,
                image: Box::new(moving.clone())
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert!(matches!(
        target.apply(
            Command::Import {
                session: child,
                image: Box::new(moving)
            },
            &mut changes
        ),
        Response::Duplicate
    ));
    assert!(matches!(
        target.apply(
            Command::Activate {
                session: child,
                generation: 2
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert!(matches!(
        source.apply(
            Command::Forward {
                session: child,
                shard: 2,
                generation: 2
            },
            &mut changes
        ),
        Response::Ok
    ));
    let mut restarted: ShardState =
        serde_json::from_slice(&serde_json::to_vec(&target).unwrap()).unwrap();
    let live = &restarted.sessions[&child];
    assert_eq!(live.generation, 2);
    assert_eq!(live.placement, Placement::Live);
    assert!(!live.importing);
    assert!(live.files.entries.contains_key("/child-activity"));
    assert!(matches!(
        restarted.apply(
            Command::FinishFork {
                session: child,
                request_hash
            },
            &mut changes
        ),
        Response::Duplicate
    ));
    // A late initial installation never overwrites the moved child's activity.
    assert!(matches!(
        restarted.apply(
            Command::ImportFork {
                session: child,
                image: Box::new(original)
            },
            &mut changes
        ),
        Response::Duplicate
    ));
    assert_eq!(restarted.sessions[&child].generation, 2);
    assert!(
        restarted.sessions[&child]
            .files
            .entries
            .contains_key("/child-activity")
    );
}

#[test]
fn initial_fork_import_without_a_receipt_cannot_create_or_replace_state() {
    let child = SessionId::new();
    let mut shard = crate::state::ShardState {
        active_protocol_version: PROTOCOL,
        ..Default::default()
    };
    let missing = SessionState {
        generation: 1,
        importing: true,
        ..Default::default()
    };
    for existing in [
        None,
        Some(SessionState {
            agent: "keep this".into(),
            ..Default::default()
        }),
    ] {
        shard.sessions.clear();
        if let Some(existing) = existing {
            shard.sessions.insert(child, existing);
        }
        let before = serde_json::to_value(&shard).unwrap();
        let mut changes = Vec::new();
        assert!(matches!(
            shard.apply(
                Command::ImportFork {
                    session: child,
                    image: Box::new(missing.clone())
                },
                &mut changes
            ),
            Response::Rejected { .. }
        ));
        assert_eq!(serde_json::to_value(&shard).unwrap(), before);
        assert!(changes.is_empty());
    }
}
