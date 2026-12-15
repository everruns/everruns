use super::*;

/// Find the tool name from a preceding assistant message that issued the tool call.
pub(super) fn find_tool_call_name(messages: &[Message], tool_msg: &Message) -> String {
    let Some(ref call_id) = tool_msg.tool_call_id else {
        return "unknown_tool".to_string();
    };

    for msg in messages.iter().rev() {
        if msg.role == MessageRole::Assistant
            && let Some(ref tool_calls) = msg.tool_calls
        {
            for tc in tool_calls {
                if tc.id == *call_id {
                    return tc.name.clone();
                }
            }
        }
    }

    "unknown_tool".to_string()
}

pub(super) fn extract_text(content: &MessageContent) -> String {
    match content {
        MessageContent::Text(t) => t.clone(),
        MessageContent::Parts(parts) => parts
            .iter()
            .filter_map(|p| match p {
                LlmContentPart::Text { text } => Some(text.clone()),
                other => crate::attachment_labels::attachment_label(other),
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}
