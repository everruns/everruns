//! Neutral conversation delivery. Identity/input are signed context; a reply
//! reference selects only among inputs the owning host already trusts.
use super::conversation::{MAX_MESSAGE_CHARS, MAX_MESSAGE_FILE_BYTES, MAX_MESSAGE_FILES};
use super::events::ConversationDelivery;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
pub const SEND_CONVERSATION_TOOL: &str = "runtime_send_message";
/// 25 MiB of attachments encoded as base64 (about 33.4 MiB), plus bounded
/// text/envelope overhead.
pub const MAX_CONVERSATION_REQUEST_BYTES: usize = 36 * 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationFile {
    pub filename: String,
    pub content_base64: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationRequest {
    pub text: String,
    pub tool_call_id: String,
    #[serde(default)]
    pub files: Vec<ConversationFile>,
    #[serde(default)]
    pub reply_to: Option<String>,
}
impl ConversationRequest {
    pub fn decoded_files(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        if self.text.chars().count() > MAX_MESSAGE_CHARS
            || self.tool_call_id.is_empty()
            || self.tool_call_id.len() > 512
            || self.files.len() > MAX_MESSAGE_FILES
            || self
                .reply_to
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 64)
        {
            return Err("invalid conversation delivery request".into());
        }
        let mut total = 0usize;
        let mut out = Vec::new();
        for file in &self.files {
            if file.filename.is_empty()
                || file.filename.len() > 255
                || file.filename.contains(['\0', '/', '\\'])
                || file.content_base64.len() > MAX_CONVERSATION_REQUEST_BYTES
            {
                return Err("invalid conversation attachment".into());
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&file.content_base64)
                .map_err(|_| "invalid attachment encoding")?;
            total = total.saturating_add(bytes.len());
            if total > MAX_MESSAGE_FILE_BYTES {
                return Err("conversation attachment byte limit exceeded".into());
            }
            out.push((file.filename.clone(), bytes));
        }
        Ok(out)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConversationReply {
    Delivered {
        delivery: Option<ConversationDelivery>,
    },
    Refused {
        message: String,
    },
    Uncertain {
        message: String,
    },
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attachment_and_text_limits_are_enforced_before_transport() {
        let mut request = ConversationRequest {
            text: "answer".into(),
            tool_call_id: "call".into(),
            reply_to: None,
            files: vec![ConversationFile {
                filename: "proof.txt".into(),
                content_base64: base64::engine::general_purpose::STANDARD.encode(b"proof"),
            }],
        };
        assert_eq!(request.decoded_files().unwrap()[0].1, b"proof");
        request.files[0].filename = "../secret".into();
        assert!(request.decoded_files().is_err());
        request.files.clear();
        request.text = "x".repeat(MAX_MESSAGE_CHARS + 1);
        assert!(request.decoded_files().is_err());
    }
    #[test]
    fn delivery_body_cannot_choose_session_or_input() {
        let base =
            serde_json::json!({"text":"Done","tool_call_id":"call","reply_to":"1791063223.531299"});
        for key in [
            "session_id",
            "input_message_id",
            "actor",
            "org",
            "url",
            "channel",
        ] {
            let mut body = base.clone();
            body[key] = serde_json::json!("forged");
            assert!(serde_json::from_value::<ConversationRequest>(body).is_err());
        }
        let request: ConversationRequest = serde_json::from_value(base).unwrap();
        assert!(request.decoded_files().unwrap().is_empty());
    }
}
