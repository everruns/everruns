use super::segments::count_omitted_images;
use super::*;
use std::collections::HashMap;

/// Build a trajectory from already selected model-view messages.
///
/// Hosts must select/mask the input messages first. This does not reconstruct
/// compaction from events. Messages carry no per-step usage or turn boundaries;
/// `final_metrics` contains only the step count. Provenance/reward may be supplied
/// through `root_extra`, with the same always-on secret scrubbing as event export.
pub fn build_trajectory_from_messages(
    session_id: Option<&str>,
    messages: &[RuntimeMessage],
    root_extra: Map<String, Value>,
    options: AtifOptions,
) -> BuiltTrajectory {
    let steps = fold_messages(messages, options.redact_content);
    let images_omitted = count_omitted_images(&steps);
    let final_metrics = json!({"total_steps": steps.len()});
    let mut document = assemble_document(session_id, None, None, final_metrics, steps, root_extra);
    sanitize_value(&mut document, false);
    BuiltTrajectory {
        document,
        images_omitted,
    }
}

/// Fold post-compaction model-view messages into ATIF steps. Mirrors the event
/// fold's step shape (user/agent steps, tool-call parts → `tool_calls[]`,
/// thinking → `reasoning_content`, tool results → `observation.results[]`) but
/// over reconstructed `RuntimeMessage`s, so it reflects exactly what the model saw.
fn fold_messages(messages: &[RuntimeMessage], redact: bool) -> Vec<Value> {
    use crate::message::RuntimeMessageRole;

    let mut steps: Vec<Value> = Vec::new();
    // Index of the agent step that trailing tool results attach observations to.
    let mut open_agent: Option<usize> = None;
    // Model-view tool result messages carry only a call id. Preserve the
    // originating tool name from prior assistant messages so structural
    // subagent links are only emitted for real spawn_agent results.
    let mut tool_names_by_call_id: HashMap<String, String> = HashMap::new();

    for message in messages {
        let ts = json!(message.created_at.to_rfc3339());
        match message.role {
            RuntimeMessageRole::System | RuntimeMessageRole::User => {
                let source = if message.role == RuntimeMessageRole::System {
                    "system"
                } else {
                    "user"
                };
                let mut omitted = Vec::new();
                let content = build_message_content(message, redact, &mut omitted);
                let mut step = Map::new();
                step.insert("timestamp".to_string(), ts);
                step.insert("source".to_string(), json!(source));
                step.insert("message".to_string(), content);
                let mut extra = Map::new();
                append_omitted_images(&mut extra, omitted);
                if !extra.is_empty() {
                    step.insert("extra".to_string(), Value::Object(extra));
                }
                steps.push(Value::Object(step));
                open_agent = None;
            }
            RuntimeMessageRole::Agent => {
                let mut omitted = Vec::new();
                let content = build_message_content(message, redact, &mut omitted);
                let mut step = Map::new();
                step.insert("timestamp".to_string(), ts);
                step.insert("source".to_string(), json!("agent"));
                step.insert("message".to_string(), content);
                // ATIF carries readable reasoning only; opaque signatures and
                // encrypted payloads are replay state and never exported.
                if let Some(thinking) = message.reasoning_display_text() {
                    let reasoning = if redact {
                        REDACTED.to_string()
                    } else {
                        thinking
                    };
                    step.insert("reasoning_content".to_string(), json!(reasoning));
                }
                let tool_calls: Vec<Value> = message
                    .tool_calls()
                    .iter()
                    .map(|tc| {
                        tool_names_by_call_id.insert(tc.id.clone(), tc.name.clone());
                        json!({
                            "tool_call_id": tc.id,
                            "function_name": tc.name,
                            "arguments": if redact {
                                Value::String(REDACTED.to_string())
                            } else {
                                tc.arguments.clone()
                            },
                        })
                    })
                    .collect();
                if !tool_calls.is_empty() {
                    step.insert("tool_calls".to_string(), Value::Array(tool_calls));
                }
                let mut extra = Map::new();
                append_omitted_images(&mut extra, omitted);
                if !extra.is_empty() {
                    step.insert("extra".to_string(), Value::Object(extra));
                }
                steps.push(Value::Object(step));
                open_agent = Some(steps.len() - 1);
            }
            RuntimeMessageRole::ToolResult => {
                let mut omitted = Vec::new();
                let tool_name = message.tool_result_content().and_then(|tr| {
                    tool_names_by_call_id
                        .get(&tr.tool_call_id)
                        .map(String::as_str)
                });
                let Some(observation) =
                    message_tool_result_observation(message, redact, &mut omitted, tool_name)
                else {
                    continue;
                };
                // Attach to the open agent step, synthesizing a bare one if a
                // tool result somehow leads (defensive; normally impossible).
                let idx = match open_agent {
                    Some(i) => i,
                    None => {
                        let mut step = Map::new();
                        step.insert("timestamp".to_string(), ts);
                        step.insert("source".to_string(), json!("agent"));
                        step.insert("message".to_string(), json!(""));
                        steps.push(Value::Object(step));
                        let i = steps.len() - 1;
                        open_agent = Some(i);
                        i
                    }
                };
                if let Value::Object(step) = &mut steps[idx] {
                    if !omitted.is_empty() {
                        match step.get_mut("extra") {
                            Some(Value::Object(m)) => append_omitted_images(m, omitted),
                            _ => {
                                let mut m = Map::new();
                                append_omitted_images(&mut m, omitted);
                                step.insert("extra".to_string(), Value::Object(m));
                            }
                        }
                    }
                    match step.get_mut("observation") {
                        Some(Value::Object(obs)) => {
                            if let Some(Value::Array(results)) = obs.get_mut("results") {
                                results.push(observation);
                            }
                        }
                        _ => {
                            step.insert(
                                "observation".to_string(),
                                json!({ "results": [observation] }),
                            );
                        }
                    }
                }
            }
        }
    }

    for (i, step) in steps.iter_mut().enumerate() {
        if let Value::Object(map) = step {
            map.insert("step_id".to_string(), json!(i + 1));
        }
    }
    steps
}

/// Build one ATIF observation from a model-view tool-result message: the
/// result/error text (plus any attached images as image ContentParts) and, when
/// the result is a subagent spawn, the `subagent_trajectory_ref` linkage.
fn message_tool_result_observation(
    message: &RuntimeMessage,
    redact: bool,
    omitted: &mut Vec<Value>,
    tool_name: Option<&str>,
) -> Option<Value> {
    let tr = message.tool_result_content()?;
    let base = if let Some(err) = &tr.error {
        format!("[error] {err}")
    } else if let Some(res) = &tr.result {
        match res {
            Value::String(s) => s.clone(),
            other => serde_json::to_string(other).unwrap_or_default(),
        }
    } else {
        String::new()
    };
    let base = if redact { REDACTED.to_string() } else { base };

    // Images carried alongside the result (tool_result_with_images) export as
    // multimodal image ContentParts, matching the event-fold behavior.
    let mut atif_parts: Vec<Value> = vec![json!({ "type": "text", "text": base.clone() })];
    let mut has_image = false;
    for part in &message.content {
        if matches!(part, ContentPart::Image(_) | ContentPart::ImageFile(_)) {
            match image_source(part, redact) {
                Some(source) => {
                    has_image = true;
                    atif_parts.push(json!({ "type": "image", "source": source }));
                }
                None => {
                    atif_parts.push(json!({ "type": "text", "text": "[image]" }));
                    omitted.extend(omitted_image_ref(part, redact));
                }
            }
        }
    }
    let content = if has_image {
        Value::Array(atif_parts)
    } else {
        Value::String(base)
    };

    let mut obs = Map::new();
    obs.insert("source_call_id".to_string(), json!(tr.tool_call_id));
    obs.insert("content".to_string(), content);
    let mut extra = Map::new();
    extra.insert(
        "status".to_string(),
        json!(if tr.error.is_some() {
            "error"
        } else {
            "success"
        }),
    );
    obs.insert("extra".to_string(), Value::Object(extra));
    // Subagent linkage parity with the event fold: only spawn_agent results
    // treat `subagent_id` as structural metadata. Other tools may return a
    // user-controlled field with that name, which must remain content and
    // therefore be redacted with the observation body.
    if tool_name == Some("spawn_agent")
        && let Some(res) = &tr.result
        && let Some(id) = res.get("subagent_id").and_then(Value::as_str)
        && !id.is_empty()
    {
        obs.insert(
            "subagent_trajectory_ref".to_string(),
            subagent_trajectory_ref(id),
        );
    }
    Some(Value::Object(obs))
}
