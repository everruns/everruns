//! Conversions between core agent-loop domain types and the provider driver
//! types in `everruns-contracts`.
//!
//! These adapters live here (not in `everruns-contracts`) because they depend on
//! core domain types (`Message`, `TurnAgent`). Keeping them
//! on the core side keeps the crate dependency one-directional: core depends on
//! everruns-contracts, never the reverse. The orphan rule also prevents these
//! from being `From` impls in core (both the `From` trait and the driver types
//! are foreign to core), so they are plain functions.

use everruns_contracts::runtime::attachments::{
    ZIP_MEDIA_TYPE, attachment_label, attachment_path, unpacked_dir,
};
use std::collections::HashMap;
use uuid::Uuid;

use crate::driver_registry::{
    LlmCallConfig, LlmCallConfigBuilder, LlmContentPart, Message, MessageContent, MessageRole,
    truncate_tool_result,
};
use crate::file_services::ResolvedFile;
use crate::image_services::ResolvedImage;
// Two message types meet in this module: the lossless stored message
// (`RuntimeMessage`, persisted via events) and the request-shaped wire message
// (`driver_registry::Message`) a driver sends upstream.
use crate::message::{ContentPart, RuntimeMessage, RuntimeMessageRole};
use crate::tool_types::ToolCall;
use crate::turn_agent::TurnAgent;

/// Convert a [`RuntimeMessage`] into a [`Message`] (text-only; images become
/// placeholders). For multimodal messages use
/// [`llm_message_from_message_with_images`].
pub fn llm_message_from_message(msg: &RuntimeMessage) -> Message {
    let role = match msg.role {
        RuntimeMessageRole::System => MessageRole::System,
        RuntimeMessageRole::User => MessageRole::User,
        RuntimeMessageRole::Agent => MessageRole::Assistant,
        RuntimeMessageRole::ToolResult => MessageRole::Tool,
    };

    let tool_calls: Vec<ToolCall> = msg
        .tool_calls()
        .into_iter()
        .map(|tc| ToolCall {
            id: tc.id.clone(),
            name: tc.name.clone(),
            arguments: tc.arguments.clone(),
        })
        .collect();
    let opaque: Vec<LlmContentPart> = msg
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::ProviderOpaque(content) => {
                Some(LlmContentPart::ProviderOpaque(content.clone()))
            }
            _ => None,
        })
        .collect();
    let fallback = msg.content_to_llm_string();
    let content = if opaque.is_empty() {
        MessageContent::Text(fallback)
    } else {
        let mut parts = opaque;
        if !fallback.is_empty() {
            parts.push(LlmContentPart::Text { text: fallback });
        }
        MessageContent::Parts(parts)
    };

    Message {
        configuration_update: None,
        tool_changes: None,
        native_tool_calls: msg
            .tool_calls()
            .iter()
            .filter_map(|call| call.native.clone())
            .collect(),
        role,
        content,
        tool_calls: if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls)
        },
        tool_call_id: msg.tool_call_id().map(|s| s.to_string()),
        tool_result_status: msg
            .metadata
            .as_ref()
            .and_then(|m| m.get(everruns_contracts::native_async::ASYNC_RESULT_STATUS))
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        phase: msg.phase,
        reasoning: msg.reasoning_parts().cloned().collect(),
    }
}

/// Convert a [`RuntimeMessage`] into a [`Message`] with resolved images.
///
/// - text parts -> `LlmContentPart::Text`
/// - inline image parts -> `LlmContentPart::Image` (data URL)
/// - image_file parts -> resolved to a data URL, or a placeholder if missing
/// - file parts (e.g. PDFs) -> resolved to `LlmContentPart::File`, or a placeholder if missing
/// - tool_call parts -> extracted to the `tool_calls` field
/// - tool_result parts -> text representation (truncated by the same backstop
///   the tool scheduler applies)
pub fn llm_message_from_message_with_images(
    msg: &RuntimeMessage,
    resolved_images: &HashMap<Uuid, ResolvedImage>,
) -> Message {
    llm_message_from_message_with_attachments(msg, resolved_images, &HashMap::new())
}

/// Convert a [`RuntimeMessage`] into a [`Message`], resolving image and file parts.
///
/// `resolved_files` maps file IDs to resolved base64 file content (e.g. PDFs).
pub fn llm_message_from_message_with_attachments(
    msg: &RuntimeMessage,
    resolved_images: &HashMap<Uuid, ResolvedImage>,
    resolved_files: &HashMap<Uuid, ResolvedFile>,
) -> Message {
    let role = match msg.role {
        RuntimeMessageRole::System => MessageRole::System,
        RuntimeMessageRole::User => MessageRole::User,
        RuntimeMessageRole::Agent => MessageRole::Assistant,
        RuntimeMessageRole::ToolResult => MessageRole::Tool,
    };

    let mut parts: Vec<LlmContentPart> = Vec::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();

    for part in &msg.content {
        match part {
            // Reasoning travels on `Message::reasoning`, not in the content
            // parts: drivers replay it in provider-native form and it must
            // never be flattened into prompt text.
            ContentPart::Reasoning(_) => {}
            ContentPart::ProviderOpaque(content) => {
                parts.push(LlmContentPart::ProviderOpaque(content.clone()));
            }
            ContentPart::Text(t) => {
                parts.push(LlmContentPart::Text {
                    text: t.text.clone(),
                });
            }
            ContentPart::Image(img) => {
                if let Some(url) = &img.url {
                    parts.push(LlmContentPart::Image { url: url.clone() });
                } else if let (Some(base64), Some(media_type)) = (&img.base64, &img.media_type) {
                    let data_url = format!("data:{};base64,{}", media_type, base64);
                    // Tool results carry PDFs through the same inline-media
                    // part as images (`ToolResultImage`); drivers need them
                    // as documents, so split them here.
                    if media_type.starts_with("image/") {
                        parts.push(LlmContentPart::Image { url: data_url });
                    } else {
                        parts.push(LlmContentPart::file(data_url, None));
                    }
                }
            }
            // A tool's own image (a screenshot) the server moved out of the
            // event into the image store. It reaches the model exactly as the
            // inline image did: same bytes, no attachment label, so the prompt
            // and its cache are unchanged by where the bytes live.
            ContentPart::ImageFile(img_file) if role == MessageRole::Tool => {
                if let Some(resolved) = resolved_images.get(&img_file.image_id.uuid()) {
                    parts.push(LlmContentPart::Image {
                        url: resolved.to_data_url(),
                    });
                } else {
                    parts.push(LlmContentPart::Text {
                        text: format!("[Image not found: {}]", img_file.image_id),
                    });
                }
            }
            ContentPart::ImageFile(img_file) => {
                // A label with the attachment's stable session path goes
                // before the bytes, so the model can reopen the image after
                // compaction drops them (session-attachments.md).
                let path = attachment_path(
                    &img_file.image_id.to_string(),
                    img_file.filename.as_deref(),
                    "image",
                );
                if let Some(resolved) = resolved_images.get(&img_file.image_id.uuid()) {
                    parts.push(LlmContentPart::text(attachment_label(
                        "image",
                        &path,
                        Some(&resolved.media_type),
                    )));
                    parts.push(LlmContentPart::Image {
                        url: resolved.to_data_url(),
                    });
                } else {
                    parts.push(LlmContentPart::Text {
                        text: format!("[Image not found: {}]", img_file.image_id),
                    });
                }
            }
            ContentPart::File(file_part) => {
                let path = attachment_path(
                    &file_part.file_id.to_string(),
                    file_part.filename.as_deref(),
                    "file",
                );
                if let Some(resolved) = resolved_files.get(&file_part.file_id.uuid()) {
                    let label = attachment_label("file", &path, Some(&resolved.media_type));
                    // Models read PDFs; a zip is unpacked into session files
                    // instead, so the model gets the folder, not the bytes.
                    if resolved.media_type == ZIP_MEDIA_TYPE {
                        parts.push(LlmContentPart::text(format!(
                            "{label}, unpacked to {}/",
                            unpacked_dir(&path)
                        )));
                    } else {
                        parts.push(LlmContentPart::text(label));
                        parts.push(LlmContentPart::file(
                            resolved.to_data_url(),
                            resolved.filename.clone().or(file_part.filename.clone()),
                        ));
                    }
                } else {
                    parts.push(LlmContentPart::Text {
                        text: format!("[File not found: {}]", file_part.file_id),
                    });
                }
            }
            ContentPart::ToolCall(tc) => {
                tool_calls.push(ToolCall {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    arguments: tc.arguments.clone(),
                });
            }
            ContentPart::ToolResult(tr) => {
                let text = if let Some(err) = &tr.error {
                    format!("Tool error: {}", err)
                } else if let Some(res) = &tr.result {
                    serde_json::to_string(res).unwrap_or_else(|_| "{}".to_string())
                } else {
                    "{}".to_string()
                };
                let text = truncate_tool_result(text);
                parts.push(LlmContentPart::Text { text });
            }
            // ContentPart lives in everruns-contracts and is non-exhaustive
            // here; a part with no LLM form is not sent.
            _ => {}
        }
    }

    let content = if parts.len() == 1 && matches!(&parts[0], LlmContentPart::Text { .. }) {
        if let LlmContentPart::Text { text } = &parts[0] {
            MessageContent::Text(text.clone())
        } else {
            MessageContent::Parts(parts)
        }
    } else if parts.is_empty() {
        MessageContent::Text(String::new())
    } else {
        MessageContent::Parts(parts)
    };

    Message {
        configuration_update: None,
        tool_changes: None,
        native_tool_calls: msg
            .tool_calls()
            .iter()
            .filter_map(|call| call.native.clone())
            .collect(),
        role,
        content,
        tool_calls: if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls)
        },
        tool_call_id: msg.tool_call_id().map(|s| s.to_string()),
        tool_result_status: msg
            .metadata
            .as_ref()
            .and_then(|m| m.get(everruns_contracts::native_async::ASYNC_RESULT_STATUS))
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        phase: msg.phase,
        reasoning: msg.reasoning_parts().cloned().collect(),
    }
}

/// Whether a message contains image_file references that need resolution.
pub fn message_has_image_files(msg: &RuntimeMessage) -> bool {
    msg.content.iter().any(|p| p.is_image_file())
}

/// Returns true if the message has any file (e.g. PDF) attachment parts.
pub fn message_has_files(msg: &RuntimeMessage) -> bool {
    msg.content.iter().any(|p| p.is_file())
}

/// Extract all image_file IDs from a message.
pub fn extract_file_ids(msg: &RuntimeMessage) -> Vec<Uuid> {
    msg.content
        .iter()
        .filter_map(|p| match p {
            ContentPart::File(f) => Some(f.file_id.uuid()),
            _ => None,
        })
        .collect()
}

/// Extract all image_file IDs from a message.
pub fn extract_image_file_ids(msg: &RuntimeMessage) -> Vec<Uuid> {
    msg.content
        .iter()
        .filter_map(|p| match p {
            ContentPart::ImageFile(f) => Some(f.image_id.uuid()),
            _ => None,
        })
        .collect()
}

/// Seed an [`LlmCallConfig`] from a [`TurnAgent`]. Fields set later by the
/// ReasonAtom (reasoning effort, speed, verbosity, metadata) are left unset.
pub fn llm_call_config_from_agent(turn_agent: &TurnAgent) -> LlmCallConfig {
    let mut config = LlmCallConfig::new(turn_agent.model.clone());
    config.temperature = turn_agent.temperature;
    config.max_tokens = turn_agent.max_tokens;
    config.tools = turn_agent.tools.clone();
    config.tool_search = turn_agent.tool_search.clone();
    config.prompt_cache = turn_agent.prompt_cache.clone();
    config.driver_options = turn_agent.driver_options.clone();
    config.parallel_tool_calls = turn_agent.parallel_tool_calls;
    config
}

/// Start an [`LlmCallConfigBuilder`] from a [`TurnAgent`].
pub fn llm_call_config_builder_from_agent(turn_agent: &TurnAgent) -> LlmCallConfigBuilder {
    LlmCallConfigBuilder::from_config(llm_call_config_from_agent(turn_agent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_registry::{LlmContentPart, MessageContent, MessageRole};
    use crate::message::{ImageFileContentPart, TextContentPart, ToolCallContentPart};
    use everruns_contracts::ProviderOpaqueContent;
    use everruns_contracts::model::ReasoningEffort;
    use serde_json::json;

    /// A screenshot stored as `image_file` reaches the model exactly as the
    /// inline screenshot did: same data URL, no attachment label.
    #[test]
    fn tool_result_image_file_converts_like_the_inline_image() {
        let image_id = everruns_contracts::typed_id::ImageId::new();
        let inline = RuntimeMessage::tool_result_with_images(
            "call_1",
            Some(json!("captured")),
            vec![everruns_contracts::tool_types::ToolResultImage {
                base64: "aGk=".into(),
                media_type: "image/png".into(),
            }],
        );
        let mut stored = RuntimeMessage::tool_result("call_1", Some(json!("captured")), None);
        stored
            .content
            .push(ContentPart::ImageFile(ImageFileContentPart::new(image_id)));
        let resolved = HashMap::from([(image_id.uuid(), ResolvedImage::new("aGk=", "image/png"))]);

        let from_inline = llm_message_from_message_with_images(&inline, &HashMap::new());
        let from_stored = llm_message_from_message_with_images(&stored, &resolved);
        assert_eq!(format!("{from_inline:?}"), format!("{from_stored:?}"));

        let missing = llm_message_from_message_with_images(&stored, &HashMap::new());
        assert!(format!("{missing:?}").contains("Image not found"));
    }

    #[test]
    fn test_resolved_parallel_tool_calls_gating() {
        let mut config = llm_call_config_from_agent(&TurnAgent::new("p", "gpt-5.2"));

        // No preference => always None.
        assert_eq!(config.resolved_parallel_tool_calls(true), None);
        assert_eq!(config.resolved_parallel_tool_calls(false), None);

        // Preference passes through only when the driver/model supports it.
        config.parallel_tool_calls = Some(true);
        assert_eq!(config.resolved_parallel_tool_calls(true), Some(true));
        assert_eq!(config.resolved_parallel_tool_calls(false), None);

        config.parallel_tool_calls = Some(false);
        assert_eq!(config.resolved_parallel_tool_calls(true), Some(false));
        assert_eq!(config.resolved_parallel_tool_calls(false), None);
    }

    #[test]
    fn test_llm_call_config_builder_from_runtime_agent() {
        let turn_agent = TurnAgent::new("You are helpful", "gpt-5.2");
        let llm_config = llm_call_config_builder_from_agent(&turn_agent).build();

        assert_eq!(llm_config.model, "gpt-5.2");
        assert!(llm_config.reasoning_effort.is_none());
        assert!(llm_config.temperature.is_none());
        assert!(llm_config.max_tokens.is_none());
        assert!(llm_config.tools.is_empty());
        assert!(llm_config.metadata.is_empty());
        // No server tools configured on the agent → none on the call config.
        assert!(llm_config.driver_options.is_empty());
        let mut populated = TurnAgent::new("prompt", "custom-model");
        populated.temperature = Some(0.25);
        populated.max_tokens = Some(321);
        populated.parallel_tool_calls = Some(false);
        populated.tools = vec![serde_json::from_value(serde_json::json!({
            "type":"builtin", "name":"lookup", "description":"Look up", "parameters":{"type":"object"}
        })).unwrap()];
        populated.tool_search = Some(crate::driver_registry::ToolSearchConfig {
            enabled: true,
            threshold: 17,
        });
        populated.prompt_cache = Some(crate::driver_registry::PromptCacheConfig {
            retention: Default::default(),
            enabled: true,
            strategy: crate::driver_registry::PromptCacheStrategy::Auto,
            gemini_cached_content: Some("cachedContents/test".into()),
        });
        for actual in [
            llm_call_config_from_agent(&populated),
            llm_call_config_builder_from_agent(&populated).build(),
        ] {
            assert_eq!(actual.model, "custom-model");
            assert_eq!(actual.temperature, Some(0.25));
            assert_eq!(actual.max_tokens, Some(321));
            assert_eq!(actual.parallel_tool_calls, Some(false));
            assert_eq!(
                serde_json::to_value(actual.tools).unwrap(),
                serde_json::to_value(&populated.tools).unwrap()
            );
            assert_eq!(
                serde_json::to_value(actual.tool_search).unwrap(),
                serde_json::json!({"enabled":true,"threshold":17})
            );
            assert_eq!(actual.prompt_cache, populated.prompt_cache);
            assert!(actual.reasoning_effort.is_none());
            assert!(actual.metadata.is_empty());
        }
    }

    #[test]
    fn runtime_agent_driver_options_flow_into_call_config() {
        // Closes the assembly loop: a capability stashes driver-namespaced
        // options on the agent, and the conversion the reason atom uses must
        // carry them through to the driver untouched.
        let mut turn_agent = TurnAgent::new("You are helpful", "openai/gpt-5-mini");
        let stashed = serde_json::json!({"server_tools": [{"type": "web_search"}]});
        turn_agent
            .driver_options
            .insert("test/routing".to_string(), stashed.clone());

        let llm_config = llm_call_config_from_agent(&turn_agent);
        assert_eq!(
            llm_config.driver_options.get("test/routing"),
            Some(&stashed)
        );
    }

    #[test]
    fn test_llm_call_config_builder_with_all_options() {
        let mut agent = TurnAgent::new("prompt", "original-model");
        agent.parallel_tool_calls = Some(false);
        agent.max_tokens = Some(12);
        let config = llm_call_config_builder_from_agent(&agent)
            .model("override-model")
            .reasoning_effort(ReasoningEffort::Medium)
            .temperature(0.5)
            .max_tokens(1000)
            .metadata(HashMap::from([
                ("session_id".into(), "old".into()),
                ("agent_id".into(), "agent_2".into()),
            ]))
            .with_metadata("session_id", "session_3")
            .with_metadata("trace", "trace_4")
            .build();
        assert_eq!(config.model, "override-model");
        assert_eq!(config.reasoning_effort, Some(ReasoningEffort::Medium));
        assert_eq!(config.temperature, Some(0.5));
        assert_eq!(config.max_tokens, Some(1000));
        assert_eq!(config.parallel_tool_calls, Some(false));
        assert_eq!(
            config.metadata,
            HashMap::from([
                ("session_id".into(), "session_3".into()),
                ("agent_id".into(), "agent_2".into()),
                ("trace".into(), "trace_4".into())
            ])
        );
    }

    #[test]
    fn test_message_has_image_files_with_image_file() {
        let mut message = RuntimeMessage::user("Just text");
        assert!(!message_has_image_files(&message));
        message
            .content
            .push(ContentPart::image_url("https://example.com/image"));
        assert!(!message_has_image_files(&message));
        message
            .content
            .push(ContentPart::image_file(crate::typed_id::ImageId::new()));
        assert!(message_has_image_files(&message));
    }

    #[test]
    fn test_extract_image_file_ids() {
        let first = crate::typed_id::ImageId::new();
        let second = crate::typed_id::ImageId::new();
        let mut message = RuntimeMessage::user("images");
        message.content.extend([
            ContentPart::image_file(first),
            ContentPart::image_url("https://example.com/inline"),
            ContentPart::image_file(second),
            ContentPart::image_file(first),
        ]);
        assert_eq!(
            extract_image_file_ids(&message),
            vec![first.uuid(), second.uuid(), first.uuid()]
        );
        assert!(extract_image_file_ids(&RuntimeMessage::user("text")).is_empty());
    }

    #[test]
    fn zip_file_part_names_its_folder_instead_of_sending_bytes() {
        use crate::file_services::ResolvedFile;

        let file_id = crate::typed_id::FileId::new();
        let mut message = RuntimeMessage::user("look at this data");
        message.content.push(ContentPart::File(
            crate::message::FileContentPart::with_filename(file_id, "data.zip"),
        ));
        let resolved = HashMap::from([(
            file_id.uuid(),
            ResolvedFile {
                base64: "UEsDBA==".to_string(),
                media_type: "application/zip".to_string(),
                filename: Some("data.zip".to_string()),
            },
        )]);

        let llm = llm_message_from_message_with_attachments(&message, &HashMap::new(), &resolved);

        let MessageContent::Parts(parts) = &llm.content else {
            panic!("expected parts");
        };
        assert_eq!(parts.len(), 2);
        let LlmContentPart::Text { text } = &parts[1] else {
            panic!("expected a label, got {:?}", parts[1]);
        };
        assert_eq!(
            text,
            &format!(
                "Attached file /attachments/{file_id}/data.zip (application/zip), \
                 unpacked to /attachments/{file_id}/data/"
            )
        );
    }

    #[test]
    fn test_file_part_resolves_to_llm_file() {
        use crate::file_services::ResolvedFile;

        let file_id = crate::typed_id::FileId::new();
        let mut message = RuntimeMessage::user("summarize this");
        message.content.push(ContentPart::file(file_id));
        assert!(message_has_files(&message));
        assert_eq!(extract_file_ids(&message), vec![file_id.uuid()]);

        let resolved = HashMap::from([(
            file_id.uuid(),
            ResolvedFile {
                base64: "JVBERi0=".to_string(),
                media_type: "application/pdf".to_string(),
                filename: Some("stored.pdf".to_string()),
            },
        )]);
        let llm = llm_message_from_message_with_attachments(&message, &HashMap::new(), &resolved);
        match &llm.content {
            MessageContent::Parts(parts) => {
                assert_eq!(parts.len(), 3);
                match &parts[1] {
                    LlmContentPart::Text { text } => assert_eq!(
                        text,
                        &format!("Attached file /attachments/{file_id}/file (application/pdf)")
                    ),
                    other => panic!("expected label, got {:?}", other),
                }
                match &parts[2] {
                    LlmContentPart::File { url, filename } => {
                        assert_eq!(url, "data:application/pdf;base64,JVBERi0=");
                        assert_eq!(filename.as_deref(), Some("stored.pdf"));
                    }
                    other => panic!("expected file part, got {:?}", other),
                }
            }
            other => panic!("expected parts, got {:?}", other),
        }

        // Missing file resolves to a placeholder, like missing images.
        let llm =
            llm_message_from_message_with_attachments(&message, &HashMap::new(), &HashMap::new());
        match &llm.content {
            MessageContent::Parts(parts) => match &parts[1] {
                LlmContentPart::Text { text } => assert!(text.contains("File not found")),
                other => panic!("expected placeholder text, got {:?}", other),
            },
            other => panic!("expected parts, got {:?}", other),
        }
    }

    #[test]
    fn test_from_message_with_images_text_only() {
        let message = RuntimeMessage {
            id: uuid::Uuid::new_v4().into(),
            role: RuntimeMessageRole::User,
            content: vec![ContentPart::Text(TextContentPart::new("Hello".to_string()))],
            phase: None,
            phase_source: None,
            controls: None,
            metadata: None,
            external_actor: None,
            created_at: chrono::Utc::now(),
        };

        let resolved = std::collections::HashMap::new();
        let llm_message = llm_message_from_message_with_images(&message, &resolved);

        assert_eq!(llm_message.role, MessageRole::User);
        match llm_message.content {
            MessageContent::Text(text) => assert_eq!(text, "Hello"),
            _ => panic!("Expected text content"),
        }
    }

    #[test]
    fn tool_result_pdf_becomes_a_file_part() {
        let message = RuntimeMessage::tool_result_with_images(
            "call_1",
            Some(serde_json::json!({"path": "/attachments/a1/report.pdf"})),
            vec![
                everruns_contracts::tool_types::ToolResultImage {
                    base64: "JVBERi0=".into(),
                    media_type: "application/pdf".into(),
                },
                everruns_contracts::tool_types::ToolResultImage {
                    base64: "iVBORw0KGgo=".into(),
                    media_type: "image/png".into(),
                },
            ],
        );

        let llm_message = llm_message_from_message_with_images(&message, &HashMap::new());

        let MessageContent::Parts(parts) = llm_message.content else {
            panic!("expected parts");
        };
        assert!(parts.iter().any(|part| matches!(
            part,
            LlmContentPart::File { url, .. } if url == "data:application/pdf;base64,JVBERi0="
        )));
        assert!(parts.iter().any(|part| matches!(
            part,
            LlmContentPart::Image { url } if url == "data:image/png;base64,iVBORw0KGgo="
        )));
    }

    #[test]
    fn test_from_message_with_images_resolved_image() {
        let first = crate::typed_id::ImageId::new();
        let second = crate::typed_id::ImageId::new();
        let mut message = RuntimeMessage::user("Look at this");
        message.content.extend([
            ContentPart::image_file(first),
            ContentPart::text("and this"),
            ContentPart::image_file(second),
        ]);
        let resolved = HashMap::from([
            (
                second.uuid(),
                ResolvedImage::new("second-data", "image/jpeg"),
            ),
            (
                Uuid::new_v4(),
                ResolvedImage::new("unused-data", "image/png"),
            ),
            (first.uuid(), ResolvedImage::new("first-data", "image/png")),
        ]);
        let actual = llm_message_from_message_with_images(&message, &resolved);
        assert_eq!(actual.role, MessageRole::User);
        assert!(
            matches!(&actual.content, MessageContent::Parts(parts) if matches!(&parts[..],
            [LlmContentPart::Text { text: a }, LlmContentPart::Text { text: la }, LlmContentPart::Image { url: b },
             LlmContentPart::Text { text: c }, LlmContentPart::Text { text: lc }, LlmContentPart::Image { url: d }]
            if a == "Look at this" && b == "data:image/png;base64,first-data" && c == "and this" && d == "data:image/jpeg;base64,second-data"
                && *la == format!("Attached image /attachments/{first}/image (image/png)")
                && *lc == format!("Attached image /attachments/{second}/image (image/jpeg)")))
        );
    }

    #[test]
    fn test_from_message_with_images_unresolved_image() {
        let image_id = crate::typed_id::ImageId::from_uuid(Uuid::from_u128(7));
        let mut message = RuntimeMessage::user("");
        message.content = vec![ContentPart::image_file(image_id)];
        let actual = llm_message_from_message_with_images(&message, &HashMap::new());
        assert_eq!(actual.role, MessageRole::User);
        let MessageContent::Text(text) = actual.content else {
            panic!("single missing-image placeholder must remain text");
        };
        assert_eq!(
            text,
            "[Image not found: img_00000000000000000000000000000007]"
        );
    }

    #[test]
    fn adapters_preserve_native_reasoning_without_flattening_replay_secrets() {
        use everruns_contracts::execution_phase::ExecutionPhase;
        use everruns_contracts::reasoning::ReasoningContentPart;
        let calls = vec![ToolCall {
            id: "call_1".into(),
            name: "lookup".into(),
            arguments: serde_json::json!({"q":"x"}),
        }];
        let reasoning = ReasoningContentPart::opaque("test")
            .with_item_id("rs_1")
            .with_signature("private-signature")
            .with_encrypted("private-encrypted");
        let mut message = RuntimeMessage::assistant_with_tools("answer", calls.clone())
            .with_phase(ExecutionPhase::Commentary);
        message
            .content
            .push(ContentPart::reasoning(reasoning.clone()));
        for (actual, expected_text) in [
            (
                llm_message_from_message(&message),
                "answer\nTool call: lookup with arguments: {\"q\":\"x\"}",
            ),
            (
                llm_message_from_message_with_images(&message, &HashMap::new()),
                "answer",
            ),
        ] {
            assert_eq!(actual.role, MessageRole::Assistant);
            assert_eq!(actual.phase, Some(ExecutionPhase::Commentary));
            assert_eq!(actual.content.to_text(), expected_text);
            assert_eq!(
                serde_json::to_value(actual.tool_calls).unwrap(),
                serde_json::to_value(&calls).unwrap()
            );
            assert_eq!(
                serde_json::to_value(actual.reasoning).unwrap(),
                serde_json::to_value(vec![reasoning.clone()]).unwrap()
            );
        }
    }

    // Moved from the runtime message tests when RuntimeMessage moved to
    // everruns-contracts: they exercise core's LLM conversion.
    #[test]
    fn native_custom_call_survives_transcript_serialization_and_conversion() {
        let native = everruns_contracts::native_async::NativeToolCall::Custom {
            call_id: "original-call".into(),
            name: "lookup".into(),
            input: "raw\nquery: \"value\"".into(),
            asynchronous: true,
        };
        let mut message = RuntimeMessage::assistant("");
        message.content.push(ContentPart::ToolCall(
            ToolCallContentPart::from_native(native.clone()).unwrap(),
        ));
        let restored: RuntimeMessage =
            serde_json::from_slice(&serde_json::to_vec(&message).unwrap()).unwrap();
        assert_eq!(restored.tool_calls()[0].native.as_ref(), Some(&native));
        let llm = crate::llm_conversions::llm_message_from_message(&restored);
        assert_eq!(llm.native_tool_calls, vec![native]);
        assert_eq!(llm.tool_calls.unwrap()[0].id, "original-call");
    }
    #[test]
    fn provider_opaque_content_persists_internally_and_is_removed_from_public_messages() {
        let opaque = ProviderOpaqueContent::new(
            "anthropic",
            json!([{"type": "thinking", "signature": "PRIVATE-SIGNATURE"}]),
        );
        let mut message = RuntimeMessage::assistant("answer");
        message
            .content
            .push(ContentPart::ProviderOpaque(opaque.clone()));

        let restored: RuntimeMessage =
            serde_json::from_slice(&serde_json::to_vec(&message).unwrap()).unwrap();
        assert!(
            restored
                .content
                .contains(&ContentPart::ProviderOpaque(opaque.clone()))
        );
        let llm = crate::llm_conversions::llm_message_from_message(&restored);
        let MessageContent::Parts(parts) = llm.content else {
            panic!("opaque replay content must use multipart provider content");
        };
        assert_eq!(
            parts,
            vec![
                LlmContentPart::ProviderOpaque(opaque),
                LlmContentPart::Text {
                    text: "answer".into()
                }
            ]
        );

        let public = restored.into_public();
        assert_eq!(public.content, vec![ContentPart::text("answer")]);
        assert!(
            !serde_json::to_string(&public)
                .unwrap()
                .contains("PRIVATE-SIGNATURE")
        );
    }
}
