//! Free helpers that read session events and reply text for reply delivery.
use std::collections::BTreeMap;

use serde_json::Value;

use super::NO_REPLY_TOOL_NAME;

/// Opening line of an agent generative-UI block.
pub(super) const RICH_FENCE: &str = "```a2ui";

/// Byte offset of the first line that opens a ```a2ui block.
pub(super) fn rich_fence_start(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with(RICH_FENCE) {
            return Some(offset + line.len() - trimmed.len());
        }
        offset += line.len();
    }
    None
}

/// Whether a `turn.started` event's origin is the platform rather than a person.
pub(super) fn is_automated_origin(data: &Value) -> bool {
    use everruns_contracts::message_origin::MessageOriginKind as Kind;
    data.get("origin")
        .and_then(|origin| origin.get("kind"))
        .cloned()
        .and_then(|kind| serde_json::from_value::<Kind>(kind).ok())
        .is_some_and(|kind| {
            matches!(
                kind,
                Kind::Schedule
                    | Kind::AgentTrigger
                    | Kind::ChannelSchedule
                    | Kind::Webhook
                    | Kind::TaskWake
                    | Kind::System
                    | Kind::TurnContinuation
            )
        })
}

/// Whether a turn failure's code means the agent's model or provider is set
/// up wrong: retrying will not help until someone who manages it acts.
pub fn is_setup_error_code(code: &str) -> bool {
    use everruns_contracts::user_facing_error::codes;
    matches!(
        code,
        codes::MODEL_UNAVAILABLE
            | codes::MODEL_NOT_CONFIGURED
            | codes::PROVIDER_MISCONFIGURED
            | codes::PROVIDER_QUOTA_EXHAUSTED
            | codes::PROVIDER_ATTESTATION_REQUIRED
            | codes::PROVIDER_REQUEST_REJECTED
    )
}

/// The text of a completed assistant message. Blank parts are not reply text:
/// a tool-calling step can carry one, and some platforms refuse empty posts.
pub fn response_text(data: &Value) -> Option<String> {
    let parts: Vec<&str> = data
        .get("message")?
        .get("content")?
        .as_array()?
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Whether a completed assistant message is an explicit agent's working note.
pub(super) fn is_working_note(data: &Value) -> bool {
    data.get("message")
        .and_then(|message| message.get("phase_source"))
        .and_then(Value::as_str)
        == Some("communication")
}

/// Whether a `tool.completed` is the agent deliberately not replying.
pub(super) fn chose_silence(data: &Value) -> bool {
    data.get("tool_name").and_then(Value::as_str) == Some(NO_REPLY_TOOL_NAME)
        && data.get("success").and_then(Value::as_bool) == Some(true)
}

/// Longest unclosed `<...` tail a stream flush holds back.
pub(super) const MAX_HELD_TOKEN_CHARS: usize = 64;

/// Where an unclosed trailing `<...` token starts in `pending`, or its length
/// when there is none.
///
/// Platforms parse `<...>` tokens (Slack's `<!here>`, `<@U123>`) from the
/// whole streamed message, and a delivery adapter can only check or rewrite a
/// token it sees whole. Holding a short unclosed tail until the next flush
/// keeps a token inside one append; a long one is not a token and goes out.
pub(super) fn open_token_start(pending: &str) -> usize {
    match pending.rfind('<') {
        Some(start)
            if !pending[start..].contains('>') && pending.len() - start <= MAX_HELD_TOKEN_CHARS =>
        {
            start
        }
        _ => pending.len(),
    }
}

pub(super) fn effect_key(kind: &str, data: &Value) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    if let Some(id) = ["tool_call_id", "message_id", "id"]
        .into_iter()
        .find_map(|name| data.get(name).and_then(Value::as_str))
    {
        return format!("{kind}:{id}");
    }
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(object) => {
                let sorted = object
                    .iter()
                    .map(|(key, value)| (key.clone(), canonical(value)))
                    .collect::<BTreeMap<_, _>>();
                Value::Object(sorted.into_iter().collect())
            }
            Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
            value => value.clone(),
        }
    }
    format!(
        "{kind}:{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(canonical(data).to_string().as_bytes()))
    )
}
