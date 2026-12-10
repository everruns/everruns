//! Messages async tools are a transcript protocol; the application owns jobs.
use super::*;
use everruns_contracts::native_async::ToolResultStatus;

pub(super) fn supported(model: &str) -> bool {
    let (model, _) = split_million_context(model);
    everruns_contracts::get_model_profile(&DriverId::Anthropic, model)
        .is_some_and(|profile| profile.supports_parameter("async_tools"))
}

pub(super) fn prepare(
    selection: Option<&BTreeMap<String, Option<Value>>>,
    config: &LlmCallConfig,
    request: &mut AnthropicRequest,
) -> Result<()> {
    let has_results = request.messages.iter().any(|message| {
        message["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|b| b.get("status").is_some()))
    });
    let Some(selection) = selection else {
        if has_results {
            return Err(AgentLoopError::config(
                "async results require native_async_tools",
            ));
        }
        return Ok(());
    };
    if !supported(&config.model) {
        return Err(AgentLoopError::config("model does not support async tools"));
    }
    if selection.is_empty() || selection.values().any(Option::is_some) {
        return Err(AgentLoopError::config(
            "Claude async tools require selected JSON-schema functions",
        ));
    }
    if config
        .tools
        .iter()
        .any(|tool| tool.name() == "wait" && tool.description() != WAIT_DESCRIPTION)
    {
        return Err(AgentLoopError::config(
            "wait is reserved for the provider async wait tool",
        ));
    }
    if request.context_management.is_some()
        || config.provider_opaque_context.is_some()
        || config.tool_baseline.is_some()
        || config.tool_search.as_ref().is_some_and(|s| s.enabled)
        || config
            .driver_options
            .keys()
            .any(|k| k.contains("message_thread"))
    {
        return Err(AgentLoopError::config(
            "async tools require direct stateless calls without compaction or tool changes",
        ));
    }
    let tools = request.tools.get_or_insert_with(Vec::new);
    if tools
        .iter()
        .any(|tool| !matches!(tool, AnthropicToolEntry::Function(_)))
    {
        return Err(AgentLoopError::config(
            "async tools cannot currently be combined with hosted toolsets",
        ));
    }
    for name in selection.keys() {
        if name == "wait" || !config.tools.iter().any(|tool| tool.name() == name) {
            return Err(AgentLoopError::config(
                "selected async tool is not a direct registered function",
            ));
        }
    }
    tools.retain(|tool| !matches!(tool, AnthropicToolEntry::Function(tool) if tool.name == "wait"));
    tools.push(AnthropicToolEntry::Raw(
        json!({"type":"wait_20261101","name":"wait","max_wait_seconds":600}),
    ));
    request.messages = normalize(std::mem::take(&mut request.messages))?;
    Ok(())
}

// Shared with core by value, not tool name alone: a user's own wait is refused.
const WAIT_DESCRIPTION: &str = "Wait for a running asynchronous tool result.";

/// Empty responses don't separate results. Coalesce each user group while
/// keeping tool output before real user text, never promoting it to approval.
fn normalize(messages: Vec<Value>) -> Result<Vec<Value>> {
    let mut output: Vec<Value> = Vec::new();
    for message in messages {
        let empty_assistant = message["role"] == "assistant"
            && message["content"].as_array().is_some_and(Vec::is_empty);
        if empty_assistant {
            continue;
        }
        if message["role"] == "user" && output.last().is_some_and(|m| m["role"] == "user") {
            let last = output
                .last_mut()
                .ok_or_else(|| AgentLoopError::config("missing message group"))?;
            let blocks = message["content"]
                .as_array()
                .ok_or_else(|| AgentLoopError::config("invalid async content"))?;
            last["content"]
                .as_array_mut()
                .ok_or_else(|| AgentLoopError::config("invalid async content"))?
                .extend(blocks.clone());
        } else {
            output.push(message);
        }
    }
    let mut running = std::collections::HashSet::new();
    let mut ended = std::collections::HashSet::new();
    let mut expected = std::collections::HashSet::new();
    for message in &mut output {
        if message["role"] == "assistant" {
            if !expected.is_empty() {
                return Err(AgentLoopError::config(
                    "tool calls require results before the next assistant response",
                ));
            }
            if let Some(blocks) = message["content"].as_array() {
                for block in blocks.iter().filter(|block| block["type"] == "tool_use") {
                    let id = block["id"]
                        .as_str()
                        .ok_or_else(|| AgentLoopError::config("tool call is missing its ID"))?
                        .to_owned();
                    if running.contains(&id) || ended.contains(&id) || !expected.insert(id) {
                        return Err(AgentLoopError::config("provider reused a tool call ID"));
                    }
                }
            }
            continue;
        }
        if message["role"] != "user" {
            continue;
        }
        let Some(blocks) = message["content"].as_array_mut() else {
            continue;
        };
        let mut results: Vec<Value> = Vec::new();
        let mut other = Vec::new();
        for block in std::mem::take(blocks) {
            if block["type"] != "tool_result" {
                other.push(block);
                continue;
            }
            let id = block["tool_use_id"]
                .as_str()
                .ok_or_else(|| AgentLoopError::config("missing tool result ID"))?
                .to_owned();
            if ended.contains(&id) {
                return Err(AgentLoopError::config(
                    "result follows a terminal async result",
                ));
            }
            if let Some(index) = results.iter().position(|b| b["tool_use_id"] == id) {
                let old = &results[index];
                if old["status"] != "running" {
                    return Err(AgentLoopError::config("duplicate terminal tool result"));
                }
                if block["status"] == "running" && !running.contains(&id) {
                    continue;
                }
                let mut newer = block;
                if running.contains(&id)
                    && let (Some(a), Some(b)) = (old["content"].as_str(), newer["content"].as_str())
                {
                    newer["content"] = json!(format!("{a}\n{b}"));
                }
                results[index] = newer;
            } else {
                results.push(block);
            }
        }
        let present: std::collections::HashSet<_> = results
            .iter()
            .filter_map(|r| r["tool_use_id"].as_str().map(str::to_owned))
            .collect();
        if !expected.is_subset(&present) {
            return Err(AgentLoopError::config(
                "tool response is missing a first result",
            ));
        }
        for result in &results {
            let id = result["tool_use_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if !expected.contains(&id) && !running.contains(&id) {
                return Err(AgentLoopError::config(
                    "late result has no running original call",
                ));
            }
            if result["status"] == "running" {
                running.insert(id);
            } else {
                running.remove(&id);
                ended.insert(id);
            }
            if result.get("status").is_some() && result.get("is_error").is_some() {
                return Err(AgentLoopError::config("status and is_error cannot coexist"));
            }
            if result["status"]
                == serde_json::to_value(ToolResultStatus::Failed).unwrap_or_default()
                && !result["content"].as_str().is_some_and(|s| !s.is_empty())
            {
                return Err(AgentLoopError::config(
                    "failed async output must contain nonempty text",
                ));
            }
        }
        expected.clear();
        results.extend(other);
        *blocks = results;
    }
    if !expected.is_empty() {
        return Err(AgentLoopError::config(
            "request ends with unanswered tool calls",
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_response_coalesces_running_into_final_before_user_text() {
        let messages = vec![
            json!({"role":"assistant","content":[{"type":"tool_use","id":"job","name":"lookup","input":{}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"job","status":"running","content":"Started"}]}),
            json!({"role":"assistant","content":[]}),
            json!({"role":"user","content":[{"type":"text","text":"Question"},{"type":"tool_result","tool_use_id":"job","content":"Done"}]}),
        ];
        let out = normalize(messages).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["content"][0]["content"], "Done");
        assert_eq!(out[1]["content"][1]["text"], "Question");
    }
    #[test]
    fn final_result_cannot_be_reopened() {
        let messages = vec![
            json!({"role":"assistant","content":[{"type":"tool_use","id":"job","name":"lookup","input":{}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"job","content":"Done"}]}),
            json!({"role":"assistant","content":[{"type":"text","text":"OK"}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"job","status":"running","content":"Again"}]}),
        ];
        assert!(normalize(messages).is_err());
        assert!(supported("claude-opus-5-5"));
        assert!(!supported("claude-sonnet-4-6"));
    }
    fn call() -> Value {
        json!({"role":"assistant","content":[{"type":"tool_use","id":"job","name":"lookup","input":{}}]})
    }
    fn result(status: Option<&str>, content: Value) -> Value {
        let mut block = json!({"type":"tool_result","tool_use_id":"job","content":content});
        if let Some(status) = status {
            block["status"] = json!(status);
        }
        json!({"role":"user","content":[block]})
    }
    #[test]
    fn rejects_missing_or_unmatched_first_results_and_invalid_failures() {
        assert!(normalize(vec![call()]).is_err());
        assert!(normalize(vec![result(Some("completed"), json!("unmatched"))]).is_err());
        assert!(normalize(vec![call(), result(Some("failed"), json!(""))]).is_err());
        assert!(
            normalize(vec![
                call(),
                result(Some("failed"), json!([{"type":"image"}]))
            ])
            .is_err()
        );
        let mut conflict = result(Some("failed"), json!("Failure"));
        conflict["content"][0]["is_error"] = json!(true);
        assert!(normalize(vec![call(), conflict]).is_err());
        assert!(normalize(vec![call(), result(Some("failed"), json!("Failure"))]).is_ok());
    }
    #[test]
    fn late_media_and_multiple_progress_updates_preserve_original_call() {
        let media = json!([{"type":"text","text":"Found"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"cG5n"}}]);
        let out = normalize(vec![
            call(),
            result(Some("running"), json!("Started")),
            json!({"role":"assistant","content":[{"type":"text","text":"Working"}]}),
            result(Some("running"), json!("Halfway")),
            result(Some("completed"), media.clone()),
        ])
        .unwrap();
        assert_eq!(out[3]["content"][0]["content"], media);
        assert_eq!(out[3]["content"][0]["tool_use_id"], "job");
        assert_eq!(out[3]["content"][0]["status"], "completed");
    }
    #[test]
    fn request_adds_builtin_wait_and_rejects_custom_wait_or_raw_selection() {
        let mut config = LlmCallConfig::new("claude-sonnet-5-5");
        config.tools.push(ToolDefinition::function(
            "lookup",
            "Read fixture",
            json!({"type":"object","properties":{}}),
        ));
        let endpoint = everruns_contracts::ProviderEndpoint::default();
        let messages = || vec![Message::text(MessageRole::User, "Look up the fixture")];
        let mut driver = AnthropicChatDriver::new();
        driver.async_tools = Some(BTreeMap::from([("lookup".into(), None)]));
        let body = serde_json::to_value(
            driver
                .prepare_request(&endpoint, messages(), &config)
                .unwrap()
                .request,
        )
        .unwrap();
        assert!(
            body.get("async_tools").is_none(),
            "selection is local, never an API field"
        );
        assert_eq!(
            body["tools"][1],
            json!({"type":"wait_20261101","name":"wait","max_wait_seconds":600})
        );
        driver.async_tools = Some(BTreeMap::from([(
            "lookup".into(),
            Some(json!({"format":"text"})),
        )]));
        assert!(
            driver
                .prepare_request(&endpoint, messages(), &config)
                .is_err()
        );
        driver.async_tools = Some(BTreeMap::from([("lookup".into(), None)]));
        config.tools.push(ToolDefinition::function(
            "wait",
            "User supplied wait",
            json!({"type":"object"}),
        ));
        assert!(
            driver
                .prepare_request(&endpoint, messages(), &config)
                .is_err()
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn batches_reject_async_selection_and_retained_running_results_before_http() {
        use everruns_contracts::batch::{BatchDriver, BatchError, BatchRequest};
        for configured in [true, false] {
            let mut driver = AnthropicChatDriver::new();
            if configured {
                driver.async_tools = Some(BTreeMap::from([("lookup".into(), None)]));
            }
            let mut message = Message::text(MessageRole::Tool, "Running");
            if !configured {
                message.tool_result_status = Some(ToolResultStatus::Running);
            }
            let error = driver
                .submit(
                    &everruns_contracts::ProviderEndpoint::default(),
                    vec![BatchRequest {
                        id: "fixture".into(),
                        messages: vec![message],
                        config: LlmCallConfig::new("claude-sonnet-5-5"),
                    }],
                    std::time::Duration::from_secs(1),
                    1024,
                )
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                BatchError::Protocol("async tools are not available in batches")
            ));
        }
    }
}
