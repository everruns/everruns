use super::*;
use chrono::Utc;
use everruns_contracts::ExecutionPhase;
use everruns_contracts::ToolCall;
use everruns_contracts::typed_id::{EventId, MessageId, SessionId, TurnId};
use everruns_core::ImageContentPart;
use everruns_core::RuntimeMessage;
use everruns_core::{
    Event, EventContext, OutputMessageCompletedData, OutputMessageDeltaData, ReasonItemData,
    ReasonThinkingDeltaData, SessionTitleUpdatedData, ToolCompletedData, ToolStartedData,
};
use serde_json::json;

fn plain() -> Box<dyn TurnText> {
    Box::new(crate::acp::text::PlainText::default())
}

/// Hides a message that is only an apology, and lets go of the text as soon
/// as it turns out to be something else.
struct NoApologies;

impl TurnText for NoApologies {
    fn hold(&mut self, text: &str) -> bool {
        "Sorry, no.".starts_with(text)
    }
    fn message_completed(&mut self, _: &OutputMessageCompletedData) -> Option<String> {
        None
    }
}

#[test]
fn held_text_is_delivered_once_when_the_host_lets_go() {
    for (accumulated_known, parts, expected) in [
        (true, ["Sorry", ", no", "."], ""),
        (
            true,
            ["Sorry", ", but", " it works."],
            "Sorry, but it works.",
        ),
        (
            false,
            ["Sorry", ", but", " it works."],
            "Sorry, but it works.",
        ),
    ] {
        let mut translator = Translator::new(Box::new(NoApologies));
        let message_id = MessageId::new();
        let mut accumulated = String::new();
        let mut received = String::new();
        for delta in parts {
            accumulated.push_str(delta);
            for update in translator.on_event(&event(EventData::OutputMessageDelta(
                OutputMessageDeltaData {
                    turn_id: TurnId::new(),
                    message_id,
                    delta: delta.into(),
                    accumulated: if accumulated_known {
                        accumulated.clone()
                    } else {
                        String::new()
                    },
                    phase: None,
                },
            ))) {
                let json = serde_json::to_value(update).unwrap();
                received.push_str(json["content"]["text"].as_str().unwrap());
            }
        }
        assert_eq!(received, expected);
    }
}

fn event(data: EventData) -> Event {
    Event {
        id: EventId::new(),
        event_type: data.event_type().to_string(),
        ts: Utc::now(),
        session_id: SessionId::new(),
        context: EventContext::empty(),
        data,
        metadata: None,
        tags: None,
        sequence: None,
    }
}

#[test]
fn streaming_deltas_become_message_chunks() {
    let mut t = Translator::new(plain());
    let message_id = MessageId::new();
    let updates = t.on_event(&event(EventData::OutputMessageDelta(
        OutputMessageDeltaData {
            turn_id: TurnId::new(),
            message_id,
            delta: "Hel".into(),
            accumulated: "Hel".into(),
            phase: None,
        },
    )));
    assert_eq!(
        updates,
        vec![SessionUpdate::AgentMessageChunk(
            protocol::text_chunk("Hel").message_id(
                agent_client_protocol::v1::schema::MessageId::new(message_id.to_string())
            )
        )]
    );
}

#[test]
fn completed_message_suppressed_after_streaming() {
    let mut t = Translator::new(plain());
    let _ = t.on_event(&event(EventData::OutputMessageDelta(
        OutputMessageDeltaData {
            turn_id: TurnId::new(),
            message_id: MessageId::new(),
            delta: "Hi".into(),
            accumulated: "Hi".into(),
            phase: None,
        },
    )));
    let completed = t.on_event(&event(EventData::OutputMessageCompleted(
        OutputMessageCompletedData {
            message: RuntimeMessage::assistant("Hi"),
            metadata: None,
            usage: None,
            error_code: None,
            error_fields: None,
            error_disclosure: None,
        },
    )));
    assert!(
        completed.is_empty(),
        "streamed text must not be re-sent: {completed:?}"
    );
}

#[test]
fn completed_message_synthesised_when_not_streamed() {
    let mut t = Translator::new(plain());
    let message = RuntimeMessage::assistant("full answer");
    let message_id = message.id;
    let updates = t.on_event(&event(EventData::OutputMessageCompleted(
        OutputMessageCompletedData {
            message,
            metadata: None,
            usage: None,
            error_code: None,
            error_fields: None,
            error_disclosure: None,
        },
    )));
    assert_eq!(
        updates,
        vec![SessionUpdate::AgentMessageChunk(
            protocol::text_chunk("full answer").message_id(
                agent_client_protocol::v1::schema::MessageId::new(message_id.to_string())
            )
        )]
    );
}

#[test]
fn completed_tool_call_message_keeps_public_commentary() {
    let mut t = Translator::new(plain());
    let mut message = RuntimeMessage::assistant_with_tools(
        "I’ll inspect the event bridge next.",
        vec![ToolCall {
            id: "call_1".into(),
            name: "read_file".into(),
            arguments: json!({ "path": "src/lib.rs" }),
        }],
    );
    let message_id = message.id;
    message.phase = Some(ExecutionPhase::Commentary);
    let updates = t.on_event(&event(EventData::OutputMessageCompleted(
        OutputMessageCompletedData {
            message,
            metadata: None,
            usage: None,
            error_code: None,
            error_fields: None,
            error_disclosure: None,
        },
    )));

    assert_eq!(
        updates,
        vec![SessionUpdate::AgentMessageChunk(
            protocol::text_chunk("I’ll inspect the event bridge next.").message_id(
                agent_client_protocol::v1::schema::MessageId::new(message_id.to_string())
            )
        )]
    );
}

#[test]
fn reasoning_summaries_render_as_thought_chunks() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ReasonItem(ReasonItemData {
        turn_id: TurnId::new(),
        provider: "openai".into(),
        model: Some("gpt-6.2-sol".into()),
        item_id: "reason_1".into(),
        summary: vec![
            "**Investigating event semantics**".into(),
            " **Comparing ACP projections** ".into(),
        ],
        token_count: None,
    })));

    assert_eq!(
        updates,
        vec![SessionUpdate::AgentThoughtChunk(protocol::text_chunk(
            "**Investigating event semantics**\n\n**Comparing ACP projections**"
        ))]
    );
}

#[test]
fn session_title_updates_session_info() {
    let mut translator = Translator::new(plain());
    let updates = translator.on_event(&event(EventData::SessionTitleUpdated(
        SessionTitleUpdatedData {
            previous_title: None,
            title: "ACP tool policy".into(),
        },
    )));

    assert_eq!(
        updates,
        vec![SessionUpdate::SessionInfoUpdate(
            SessionInfoUpdate::new().title("ACP tool policy")
        )]
    );
    assert_eq!(
        serde_json::to_value(&updates[0]).unwrap(),
        json!({
            "sessionUpdate": "session_info_update",
            "title": "ACP tool policy"
        })
    );
}

#[test]
fn thinking_deltas_become_thought_chunks() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ReasonThinkingDelta(
        ReasonThinkingDeltaData {
            turn_id: TurnId::new(),
            delta: "pondering".into(),
            accumulated: "pondering".into(),
        },
    )));
    assert_eq!(
        updates,
        vec![SessionUpdate::AgentThoughtChunk(protocol::text_chunk(
            "pondering"
        ))]
    );
}

#[test]
fn tool_started_uses_in_progress_status_with_semantic_kind() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ToolStarted(ToolStartedData {
        tool_call: ToolCall {
            id: "call_1".into(),
            name: "bash".into(),
            arguments: json!({ "command": "ls" }),
        },
        tool_call_fingerprint: None,
        display_name: Some("Bash".into()),
        narration: Some("Listing files".into()),
        side_effect_class: None,
    })));
    assert_eq!(
        updates,
        vec![SessionUpdate::ToolCall(
            protocol::ToolCall::new("call_1", "Listing files")
                .name("bash")
                .kind(ToolKind::Execute)
                .status(ToolCallStatus::InProgress)
                .raw_input(json!({ "command": "ls" })),
        )]
    );
    assert!(t.progress(60).unwrap().contains("bash"));
    let serialized = serde_json::to_value(&updates[0]).unwrap();
    assert_eq!(serialized["status"], "in_progress");
    assert_eq!(
        match &updates[0] {
            SessionUpdate::ToolCall(call) => call.kind,
            other => panic!("expected tool call, got {other:?}"),
        },
        ToolKind::Execute
    );
    assert_eq!(serialized["kind"], "execute");
}

#[test]
fn tool_kind_classifies_builtin_and_mcp_tools() {
    assert_eq!(tool_kind("read_file"), ToolKind::Read);
    assert_eq!(tool_kind("repo_map"), ToolKind::Search);
    assert_eq!(tool_kind("web_fetch"), ToolKind::Fetch);
    assert_eq!(tool_kind("edit_file"), ToolKind::Edit);
    assert_eq!(tool_kind("bash"), ToolKind::Execute);
    assert_eq!(tool_kind("progress_checkpoint"), ToolKind::Think);
    assert_eq!(tool_kind("mcp_repo__list_files"), ToolKind::Read);
    assert_eq!(tool_kind("mcp_repo__search_files"), ToolKind::Search);
    assert_eq!(tool_kind("mcp_repo__build_repo_map"), ToolKind::Search);
    assert_eq!(tool_kind("mcp_repo__custom_action"), ToolKind::Execute);
}

#[test]
fn mcp_tool_started_emits_semantic_kind_on_the_acp_update() {
    let mut translator = Translator::new(plain());
    let updates = translator.on_event(&event(EventData::ToolStarted(ToolStartedData {
        tool_call: ToolCall {
            id: "call_1".into(),
            name: "mcp_repo__build_repo_map".into(),
            arguments: json!({ "path": "src" }),
        },
        tool_call_fingerprint: None,
        display_name: Some("Build repo map".into()),
        narration: Some("Build repo map: src".into()),
        side_effect_class: None,
    })));

    let serialized = serde_json::to_value(&updates[0]).unwrap();
    assert_eq!(serialized["title"], "Build repo map: src");
    assert_eq!(serialized["kind"], "search");
}

#[test]
fn tool_completed_failure_maps_to_failed_status() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ToolCompleted(ToolCompletedData {
        tool_call_id: "call_1".into(),
        tool_name: "bash".into(),
        tool_call_fingerprint: None,
        tool_result_fingerprint: None,
        display_name: None,
        success: false,
        status: "error".into(),
        command_outcome: None,
        result: None,
        error: Some("boom".into()),
        duration_ms: None,
        capability_id: None,
        capability_name: None,
        narration: None,
        acted_as: None,
        executed_arguments: None,
        executed_arguments_truncated: false,
        details: None,
        severity: None,
        worker_thread_cpu_ns: None,
    })));
    assert_eq!(updates.len(), 1);
    match &updates[0] {
        SessionUpdate::ToolCallUpdate(update) => {
            assert_eq!(update.tool_call_id.to_string(), "call_1");
            assert_eq!(update.fields.status, Some(ToolCallStatus::Failed));
            assert_eq!(
                update.fields.content,
                Some(vec![protocol::content("error: boom")])
            );
        }
        other => panic!("expected tool_call_update, got {other:?}"),
    }
}

#[test]
fn shell_output_is_visible_once_on_v1_and_left_to_the_terminal_on_v2() {
    let result = json!({"exit_code": 1, "stdout": "partial", "stderr": "oops"});
    let completed = event(EventData::ToolCompleted(ToolCompletedData::success(
        "build".into(),
        "bash".into(),
        vec![ContentPart::text(result.to_string())],
        None,
    )));
    for terminal_updates in [false, true] {
        let mut translator = Translator::new(plain());
        translator.terminal_updates = terminal_updates;
        let updates = translator.on_event(&completed);
        let message = serde_json::to_string(&updates).unwrap();
        for word in ["partial", "oops"] {
            assert_eq!(
                message.matches(word).count(),
                usize::from(!terminal_updates)
            );
        }
    }
}

#[test]
fn tool_completed_failure_with_result_payload_still_includes_error_content() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ToolCompleted(ToolCompletedData {
        tool_call_id: "call_1".into(),
        tool_name: "web_fetch".into(),
        tool_call_fingerprint: None,
        tool_result_fingerprint: None,
        display_name: Some("Web Fetch".into()),
        success: false,
        status: "error".into(),
        command_outcome: None,
        result: Some(vec![ContentPart::text(json!({ "ok": false }).to_string())]),
        error: Some("Invalid URL: must start with http:// or https://".into()),
        duration_ms: None,
        capability_id: None,
        capability_name: None,
        narration: None,
        acted_as: None,
        executed_arguments: None,
        executed_arguments_truncated: false,
        details: None,
        severity: None,
        worker_thread_cpu_ns: None,
    })));
    assert_eq!(updates.len(), 1);
    match &updates[0] {
        SessionUpdate::ToolCallUpdate(update) => {
            assert_eq!(update.fields.status, Some(ToolCallStatus::Failed));
            assert_eq!(
                update.fields.raw_output,
                Some(json!({
                    "message": "Invalid URL: must start with http:// or https://"
                }))
            );
            assert_eq!(
                update.fields.content,
                Some(vec![protocol::content(
                    "error: Invalid URL: must start with http:// or https://"
                )])
            );
        }
        other => panic!("expected tool_call_update, got {other:?}"),
    }
}

#[test]
fn write_todos_started_becomes_plan() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ToolStarted(ToolStartedData {
        tool_call: ToolCall {
            id: "call_todos".into(),
            name: "write_todos".into(),
            arguments: json!({
                "todos": [
                    { "content": "first", "status": "completed" },
                    { "content": "second", "status": "in_progress" },
                    { "content": "third", "status": "pending" },
                ]
            }),
        },
        tool_call_fingerprint: None,
        display_name: None,
        narration: None,
        side_effect_class: None,
    })));
    assert_eq!(
        updates,
        vec![SessionUpdate::Plan(Plan::new(vec![
            PlanEntry::new(
                "first",
                PlanEntryPriority::Medium,
                PlanEntryStatus::Completed,
            ),
            PlanEntry::new(
                "second",
                PlanEntryPriority::Medium,
                PlanEntryStatus::InProgress,
            ),
            PlanEntry::new("third", PlanEntryPriority::Medium, PlanEntryStatus::Pending,),
        ]))]
    );
}

#[test]
fn duplicate_event_id_is_ignored() {
    let mut t = Translator::new(plain());
    let ev = event(EventData::OutputMessageDelta(OutputMessageDeltaData {
        turn_id: TurnId::new(),
        message_id: MessageId::new(),
        delta: "x".into(),
        accumulated: "x".into(),
        phase: None,
    }));
    assert_eq!(t.on_event(&ev).len(), 1);
    assert_eq!(t.on_event(&ev).len(), 0, "second delivery must be ignored");
}

#[test]
fn replay_mode_emits_user_messages() {
    let mut t = Translator::for_replay(plain());
    let mut message = RuntimeMessage::user("prior prompt");
    message
        .content
        .push(ContentPart::Image(ImageContentPart::from_base64(
            "aGVsbG8=",
            "image/png",
        )));
    let message_id = message.id;
    let updates = t.on_event(&event(EventData::InputMessage(
        everruns_core::events::InputMessageData::new(message),
    )));
    assert_eq!(
        updates,
        vec![
            SessionUpdate::UserMessageChunk(protocol::text_chunk("prior prompt").message_id(
                agent_client_protocol::v1::schema::MessageId::new(message_id.to_string())
            )),
            SessionUpdate::UserMessageChunk(
                protocol::ContentChunk::new(ContentBlock::Image(ImageContent::new(
                    "aGVsbG8=",
                    "image/png",
                )))
                .message_id(agent_client_protocol::v1::schema::MessageId::new(
                    message_id.to_string()
                ))
            ),
        ]
    );
}

#[test]
fn replay_mode_reconstructs_tool_calls_from_completed_agent_messages() {
    let mut t = Translator::for_replay(plain());
    let message = RuntimeMessage::assistant_with_tools(
        "",
        vec![ToolCall {
            id: "call_1".into(),
            name: "bash".into(),
            arguments: json!({ "command": "ls" }),
        }],
    );

    let updates = t.on_event(&event(EventData::OutputMessageCompleted(
        OutputMessageCompletedData {
            message,
            metadata: None,
            usage: None,
            error_code: None,
            error_fields: None,
            error_disclosure: None,
        },
    )));

    assert_eq!(
        updates,
        vec![SessionUpdate::ToolCall(
            protocol::ToolCall::new("call_1", "bash")
                .name("bash")
                .kind(ToolKind::Execute)
                .status(ToolCallStatus::InProgress)
                .raw_input(json!({ "command": "ls" })),
        )]
    );
}

#[test]
fn replay_mode_does_not_duplicate_a_reconstructed_tool_start() {
    let mut t = Translator::for_replay(plain());
    let call = ToolCall {
        id: "call_1".into(),
        name: "bash".into(),
        arguments: json!({ "command": "ls" }),
    };
    let completed = event(EventData::OutputMessageCompleted(
        OutputMessageCompletedData {
            message: RuntimeMessage::assistant_with_tools("", vec![call.clone()]),
            metadata: None,
            usage: None,
            error_code: None,
            error_fields: None,
            error_disclosure: None,
        },
    ));
    let started = event(EventData::ToolStarted(ToolStartedData {
        tool_call: call,
        tool_call_fingerprint: None,
        display_name: Some("Bash".into()),
        narration: Some("Listing files".into()),
        side_effect_class: None,
    }));

    assert_eq!(t.on_event(&completed).len(), 1);
    assert!(t.on_event(&started).is_empty());
}

#[test]
fn replay_mode_never_emits_an_orphaned_tool_completion() {
    let mut t = Translator::for_replay(plain());
    let updates = t.on_event(&event(EventData::ToolCompleted(ToolCompletedData {
        tool_call_id: "call_1".into(),
        tool_name: "bash".into(),
        tool_call_fingerprint: None,
        tool_result_fingerprint: None,
        display_name: Some("Bash".into()),
        success: true,
        status: "success".into(),
        command_outcome: None,
        result: None,
        error: None,
        duration_ms: None,
        capability_id: None,
        capability_name: None,
        narration: Some("Listed files".into()),
        acted_as: None,
        executed_arguments: None,
        executed_arguments_truncated: false,
        details: None,
        severity: None,
        worker_thread_cpu_ns: None,
    })));

    assert_eq!(updates.len(), 2);
    match (&updates[0], &updates[1]) {
        (SessionUpdate::ToolCall(call), SessionUpdate::ToolCallUpdate(update)) => {
            assert_eq!(call.tool_call_id.to_string(), "call_1");
            assert_eq!(call.title, "Listed files");
            assert_eq!(update.tool_call_id.to_string(), "call_1");
            assert_eq!(update.fields.title.as_deref(), Some("Listed files"));
            assert_eq!(update.fields.status, Some(ToolCallStatus::Completed));
        }
        other => panic!("expected tool call followed by completion, got {other:?}"),
    }
}

#[test]
fn live_mode_suppresses_user_messages() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::InputMessage(
        everruns_core::events::InputMessageData::new(RuntimeMessage::user("current prompt")),
    )));
    assert!(updates.is_empty());
}

#[test]
fn tool_completed_image_is_forwarded_to_the_client() {
    let mut t = Translator::new(plain());
    let updates = t.on_event(&event(EventData::ToolCompleted(
        ToolCompletedData::success(
            "call_img".into(),
            "read_file".into(),
            vec![
                ContentPart::text(
                    json!({
                        "path": "/tmp/shot.png",
                        "size_bytes": 12,
                        "mime_type": "image/png",
                        "kind": "image",
                    })
                    .to_string(),
                ),
                ContentPart::Image(ImageContentPart::from_base64(
                    "ZmFrZQ==".to_owned(),
                    "image/png".to_owned(),
                )),
            ],
            None,
        ),
    )));
    assert_eq!(updates.len(), 1);
    match &updates[0] {
        SessionUpdate::ToolCallUpdate(update) => {
            let content = update.fields.content.as_ref().expect("content");
            assert!(content.len() >= 2, "text plus image, got {content:?}");
            assert!(matches!(
                &content[1],
                ToolCallContent::Content(protocol_content)
                    if matches!(
                        protocol_content.content,
                        ContentBlock::Image(_)
                    )
            ));
        }
        other => panic!("expected tool_call_update, got {other:?}"),
    }
}

#[test]
fn only_publish_safe_structured_fields() {
    assert_eq!(
        structured_result("bash", &json!({"exit_code":2,"stdout":"secret"})),
        Some(json!({"exitCode":2}))
    );
    let search = json!({"results":[{"title":"Docs","url":"https://example.com","internal":"omit"},{"url":"file:///private"}]});
    assert_eq!(
        structured_result("web_search", &search),
        Some(json!({"sources":[{"title":"Docs","url":"https://example.com"}]}))
    );
    assert!(structured_result("unknown", &search).is_none());
}
