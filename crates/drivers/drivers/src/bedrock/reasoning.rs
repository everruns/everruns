//! Preserve complete reasoning artifacts, including Ergo's encrypted blocks.
//! Opaque bytes travel as base64 replay state, never as assistant text.
use base64::prelude::*;
use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct PendingReasoning {
    text: String,
    signature: String,
    redacted: Vec<u8>,
}

impl PendingReasoning {
    /// Fold one `reasoningContent` delta: `{"text"}`, `{"signature"}` or
    /// `{"redactedContent": base64}`.
    pub fn push(&mut self, delta: &Value) {
        if let Some(text) = delta["text"].as_str() {
            self.text.push_str(text);
        } else if let Some(signature) = delta["signature"].as_str() {
            self.signature.push_str(signature);
        } else if let Some(bytes) = delta["redactedContent"]
            .as_str()
            .and_then(|encoded| BASE64_STANDARD.decode(encoded).ok())
        {
            self.redacted.extend_from_slice(&bytes);
        }
    }

    pub fn finish(self) -> ReasoningContentPart {
        let mut part = ReasoningContentPart::opaque("bedrock");
        if !self.redacted.is_empty() {
            part.encrypted = Some(BASE64_STANDARD.encode(self.redacted));
            part.text = Some(ReasoningText::Redacted);
        } else {
            if !self.text.is_empty() {
                part.text = Some(ReasoningText::Plain { text: self.text });
            }
            if !self.signature.is_empty() {
                part.signature = Some(self.signature);
            }
        }
        part
    }
}

/// Read a whole `reasoningContent` block: `{"reasoningText": {"text",
/// "signature"}}` or `{"redactedContent": base64}`.
pub(super) fn from_block(block: &Value) -> Option<ReasoningContentPart> {
    let mut pending = PendingReasoning::default();
    if let Some(text) = block.get("reasoningText") {
        pending.text = text["text"].as_str().unwrap_or_default().to_owned();
        pending.signature = text["signature"].as_str().unwrap_or_default().to_owned();
    } else {
        let encoded = block["redactedContent"].as_str()?;
        pending.redacted = BASE64_STANDARD.decode(encoded).ok()?;
    }
    Some(pending.finish())
}

/// The assistant content block that replays a stored Bedrock reasoning part.
pub(super) fn replay(part: &ReasoningContentPart) -> Option<Value> {
    if part.provider != "bedrock" {
        return None;
    }
    let block = if let Some(encrypted) = &part.encrypted {
        let bytes = BASE64_STANDARD.decode(encrypted).ok()?;
        json!({"redactedContent": BASE64_STANDARD.encode(bytes)})
    } else if let Some(ReasoningText::Plain { text }) = &part.text {
        let mut reasoning = json!({"text": text});
        if let Some(signature) = &part.signature {
            reasoning["signature"] = json!(signature);
        }
        json!({"reasoningText": reasoning})
    } else {
        return None;
    };
    Some(json!({"reasoningContent": block}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_stream_blocks_round_trip_without_losing_fragmented_signatures() {
        let mut pending = PendingReasoning::default();
        pending.push(&json!({"text": "reason "}));
        pending.push(&json!({"text": "text"}));
        pending.push(&json!({"signature": "sig-"}));
        pending.push(&json!({"signature": "complete"}));
        let part = pending.finish();
        let block = replay(&part).expect("complete signed reasoning must be replayable");
        let restored = from_block(&block["reasoningContent"]).unwrap();
        assert_eq!(restored.display_text().as_deref(), Some("reason text"));
        assert_eq!(restored.signature.as_deref(), Some("sig-complete"));
        assert!(restored.encrypted.is_none());
    }

    #[test]
    fn opaque_stream_fragments_never_become_display_text() {
        let mut pending = PendingReasoning::default();
        pending.push(&json!({"redactedContent": BASE64_STANDARD.encode([0, 255])}));
        pending.push(&json!({"redactedContent": BASE64_STANDARD.encode([1, 254])}));
        let part = pending.finish();
        assert!(part.display_text().is_none());
        let block = replay(&part).expect("opaque reasoning must remain an opaque block");
        assert_eq!(
            block,
            json!({"reasoningContent": {"redactedContent": BASE64_STANDARD.encode([0, 255, 1, 254])}})
        );
    }

    #[test]
    fn replay_rejects_foreign_artifacts_and_malformed_encoding() {
        let mut part = ReasoningContentPart::opaque("bedrock");
        part.encrypted = Some("not base64!".into());
        assert!(replay(&part).is_none());
        part.encrypted = Some(BASE64_STANDARD.encode(b"opaque"));
        part.provider = "other-provider".into();
        assert!(replay(&part).is_none());
    }
}
