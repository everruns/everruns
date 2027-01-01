//! Default words for a turn: message text as the model wrote it, tool results
//! as bounded text.

use everruns_core::{ContentPart, OutputMessageCompletedData, ToolCompletedData};
use serde_json::Value;

use super::host::{TurnText, default_message_text};

/// Longest tool result shown in a client.
const MAX_SUMMARY_BYTES: usize = 8 * 1024;

/// The words [`AcpServer`](super::AcpServer) uses.
#[derive(Default)]
pub(super) struct PlainText {
    /// The engine told the person about a failure as an assistant message.
    told_failure: bool,
}

impl TurnText for PlainText {
    fn message_started(&mut self) {
        self.told_failure = false;
    }

    fn message_completed(&mut self, message: &OutputMessageCompletedData) -> Option<String> {
        self.told_failure = message.error_code.is_some();
        default_message_text(message)
    }

    fn explains(&self, error: &str) -> Option<String> {
        self.told_failure.then(|| error.trim().to_string())
    }
}

/// The payload a tool returned: the runtime keeps structured results as JSON
/// text in the first text part.
pub(super) fn result_value(data: &ToolCompletedData) -> Option<Value> {
    data.result.as_ref()?.iter().find_map(|part| match part {
        ContentPart::Text(text) => serde_json::from_str(&text.text).ok(),
        _ => None,
    })
}

pub(super) fn tool_summary(data: &ToolCompletedData) -> String {
    if let Some(error) = data.error.as_deref().filter(|_| !data.success) {
        return bounded(&format!("error: {}", error.trim()));
    }
    let result = result_value(data);
    if data.tool_name == "bash" {
        let exit = data
            .command_outcome
            .map(|outcome| i64::from(outcome.exit_code))
            .or_else(|| result.as_ref()?.get("exit_code")?.as_i64());
        return exit.map(|code| format!("exit={code}")).unwrap_or_default();
    }
    let text = data
        .result
        .iter()
        .flatten()
        .filter_map(|part| match part {
            ContentPart::Text(text) => Some(match serde_json::from_str::<Value>(&text.text) {
                // A result that is one string or a small object reads better
                // without its JSON quoting.
                Ok(Value::String(text)) => text,
                Ok(value @ (Value::Object(_) | Value::Array(_))) => {
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.text.clone())
                }
                _ => text.text.clone(),
            }),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    bounded(text.trim())
}

fn bounded(text: &str) -> String {
    truncated(text, MAX_SUMMARY_BYTES)
}

/// `text` up to `limit` bytes, saying so when it was cut.
pub(super) fn truncated(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    format!(
        "{}\n… Output truncated.",
        &text[..text.floor_char_boundary(limit)]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(tool: &str, success: bool, text: &str, error: Option<&str>) -> ToolCompletedData {
        serde_json::from_value(serde_json::json!({
            "tool_call_id": "c", "tool_name": tool, "success": success,
            "status": if success { "success" } else { "error" },
            "result": [{ "type": "text", "text": text }], "error": error,
        }))
        .unwrap()
    }

    #[test]
    fn results_read_as_text_within_a_limit() {
        assert_eq!(tool_summary(&completed("add", true, "\"4\"", None)), "4");
        assert_eq!(tool_summary(&completed("add", true, "4", None)), "4");
        assert_eq!(
            tool_summary(&completed(
                "bash",
                true,
                r#"{"exit_code":2,"stdout":"x"}"#,
                None
            )),
            "exit=2"
        );
        assert_eq!(
            tool_summary(&completed("add", false, "", Some("no such file"))),
            "error: no such file"
        );
        let long = tool_summary(&completed("read", true, &"é".repeat(8000), None));
        assert!(long.len() < MAX_SUMMARY_BYTES + 40 && long.ends_with("truncated."));
    }
}
