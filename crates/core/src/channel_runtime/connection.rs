//! Reading a missing sign-in out of a turn's tool events.
//!
//! A tool that cannot run until someone signs in returns a structured result:
//! an MCP server's `{"code": "connection_required", "server", ...}`, or a
//! built-in tool's `{"connection_required": {"provider", ...}}`. The browser
//! console pauses the turn on a Connect card (the `setup_connection` hint). A
//! surface that cannot pause (a channel, an MCP client, a published chat)
//! reads the same result after the call and shows a sign-in prompt instead,
//! so the person gets a link rather than a raw provider id in prose.

use serde_json::Value;

use super::{ConnectionPrompt, ConnectionPromptSubject};

/// The sign-in a tool event's data says is missing, or `None` for every other
/// event. A `tool.completed` names it in its result. A stopped call on the
/// data plane has no result, only its error text, and names the sign-in in the
/// `setup_connection` request (`tool.call_requested`) that follows.
pub fn connection_prompt(data: &Value) -> Option<ConnectionPrompt> {
    if let Some(calls) = data.get("tool_calls").and_then(Value::as_array) {
        let asked = calls
            .iter()
            .find(|call| text(call, "name").as_deref() == Some("setup_connection"))?;
        return prompt_from(None, asked.get("arguments")?);
    }
    let payload = result_json(data)?;
    let (server, required) =
        if payload.get("code").and_then(Value::as_str) == Some("connection_required") {
            let server = text(&payload, "server");
            (server, &payload)
        } else {
            let required = payload.get("connection_required")?;
            // A provider-only requirement keeps its historical string shape.
            if let Some(provider) = required.as_str().map(str::trim).filter(|p| !p.is_empty()) {
                return Some(ConnectionPrompt {
                    server: provider.to_string(),
                    provider: provider.to_string(),
                    subject: ConnectionPromptSubject::User,
                    setup_url: None,
                });
            }
            (None, required)
        };
    prompt_from(server, required)
}

fn prompt_from(server: Option<String>, required: &Value) -> Option<ConnectionPrompt> {
    let provider = text(required, "provider")?;
    let subject = match required.get("subject").and_then(Value::as_str) {
        Some("agent") => ConnectionPromptSubject::Agent,
        _ => ConnectionPromptSubject::User,
    };
    Some(ConnectionPrompt {
        server: server.unwrap_or_else(|| provider.clone()),
        provider,
        subject,
        setup_url: text(required, "setup_url"),
    })
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// The first text part of a tool result, parsed as JSON.
fn result_json(data: &Value) -> Option<Value> {
    let text = data.get("result")?.as_array()?.iter().find_map(|part| {
        (part.get("type")?.as_str()? == "text")
            .then(|| part.get("text")?.as_str())
            .flatten()
    })?;
    serde_json::from_str(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn completed(result: Value) -> Value {
        json!({
            "tool_name": "mcp_stend__publish",
            "success": false,
            "result": [{"type": "text", "text": result.to_string()}],
        })
    }

    #[test]
    fn reads_an_mcp_server_that_needs_the_agent_signed_in() {
        let prompt = connection_prompt(&completed(json!({
            "code": "connection_required",
            "server": "stend",
            "provider": "mcp_oauth_1",
            "subject": "agent",
            "setup_url": "/agents/agent_1?tab=mcp",
        })))
        .unwrap();
        assert_eq!(prompt.server, "stend");
        assert_eq!(prompt.subject, ConnectionPromptSubject::Agent);
        assert_eq!(prompt.setup_url.as_deref(), Some("/agents/agent_1?tab=mcp"));
        assert!(prompt.text().contains("MCP tab"));
    }

    #[test]
    fn reads_a_built_in_tool_that_needs_the_person_connected() {
        let prompt = connection_prompt(&completed(json!({
            "connection_required": {"provider": "github", "subject": "user",
                "setup_url": "/settings/connections"},
            "error": "GitHub is not connected",
        })))
        .unwrap();
        assert_eq!(prompt.server, "github");
        assert_eq!(prompt.subject, ConnectionPromptSubject::User);
    }

    #[test]
    fn reads_a_provider_only_requirement() {
        let prompt = connection_prompt(&completed(json!({
            "connection_required": "daytona", "error": "x",
        })))
        .unwrap();
        assert_eq!(prompt.provider, "daytona");
        assert_eq!(prompt.setup_url, None);
    }

    #[test]
    fn reads_the_request_of_a_call_stopped_on_the_data_plane() {
        let requested = |name: &str| {
            json!({ "tool_calls": [{ "id": "setup_conn_1", "name": name, "arguments": {
                "provider": "mcp_oauth_1", "subject": "user",
                "setup_url": "/settings/connections",
            }}]})
        };
        let prompt = connection_prompt(&requested("setup_connection")).unwrap();
        assert_eq!(prompt.provider, "mcp_oauth_1");
        assert_eq!(prompt.subject, ConnectionPromptSubject::User);
        assert_eq!(prompt.setup_url.as_deref(), Some("/settings/connections"));
        assert!(connection_prompt(&requested("ask_user")).is_none());
    }

    #[test]
    fn ignores_every_other_result() {
        assert!(connection_prompt(&completed(json!({"ok": true}))).is_none());
        assert!(connection_prompt(&json!({"tool_name": "x", "result": []})).is_none());
        assert!(
            connection_prompt(&completed(json!({"code": "connection_required"}))).is_none(),
            "a result without a provider names nothing to sign in to"
        );
    }
}
