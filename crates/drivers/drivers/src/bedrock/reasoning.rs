//! Preserve complete reasoning artifacts, including Ergo's encrypted blocks.
//! Opaque bytes travel as base64 replay state, never as assistant text.
use aws_sdk_bedrockruntime::types::{
    ContentBlock, ReasoningContentBlock, ReasoningContentBlockDelta, ReasoningTextBlock,
};
use aws_smithy_types::Blob;
use base64::prelude::*;
use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};

#[derive(Default)]
pub(super) struct PendingReasoning {
    text: String,
    signature: String,
    redacted: Vec<u8>,
}

impl PendingReasoning {
    pub fn push(&mut self, delta: &ReasoningContentBlockDelta) {
        match delta {
            ReasoningContentBlockDelta::Text(text) => self.text.push_str(text),
            ReasoningContentBlockDelta::Signature(signature) => self.signature.push_str(signature),
            ReasoningContentBlockDelta::RedactedContent(bytes) => {
                self.redacted.extend_from_slice(bytes.as_ref())
            }
            _ => {}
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

pub(super) fn from_block(block: &ReasoningContentBlock) -> Option<ReasoningContentPart> {
    let mut pending = PendingReasoning::default();
    match block {
        ReasoningContentBlock::ReasoningText(text) => {
            pending.text = text.text().to_owned();
            pending.signature = text.signature().unwrap_or_default().to_owned();
        }
        ReasoningContentBlock::RedactedContent(bytes) => {
            pending.redacted.extend_from_slice(bytes.as_ref())
        }
        _ => return None,
    }
    Some(pending.finish())
}

pub(super) fn replay(part: &ReasoningContentPart) -> Option<ContentBlock> {
    if part.provider != "bedrock" {
        return None;
    }
    let block = if let Some(encrypted) = &part.encrypted {
        ReasoningContentBlock::RedactedContent(Blob::new(BASE64_STANDARD.decode(encrypted).ok()?))
    } else if let Some(ReasoningText::Plain { text }) = &part.text {
        ReasoningContentBlock::ReasoningText(
            ReasoningTextBlock::builder()
                .text(text)
                .set_signature(part.signature.clone())
                .build()
                .ok()?,
        )
    } else {
        return None;
    };
    Some(ContentBlock::ReasoningContent(block))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_stream_blocks_round_trip_without_losing_fragmented_signatures() {
        let mut pending = PendingReasoning::default();
        pending.push(&ReasoningContentBlockDelta::Text("reason ".into()));
        pending.push(&ReasoningContentBlockDelta::Text("text".into()));
        pending.push(&ReasoningContentBlockDelta::Signature("sig-".into()));
        pending.push(&ReasoningContentBlockDelta::Signature("complete".into()));
        let part = pending.finish();
        let Some(ContentBlock::ReasoningContent(block)) = replay(&part) else {
            panic!("complete signed reasoning must be replayable");
        };
        let restored = from_block(&block).unwrap();
        assert_eq!(restored.display_text().as_deref(), Some("reason text"));
        assert_eq!(restored.signature.as_deref(), Some("sig-complete"));
        assert!(restored.encrypted.is_none());
    }

    #[test]
    fn opaque_stream_fragments_never_become_display_text() {
        let mut pending = PendingReasoning::default();
        pending.push(&ReasoningContentBlockDelta::RedactedContent(Blob::new([
            0, 255,
        ])));
        pending.push(&ReasoningContentBlockDelta::RedactedContent(Blob::new([
            1, 254,
        ])));
        let part = pending.finish();
        assert!(part.display_text().is_none());
        let Some(ContentBlock::ReasoningContent(ReasoningContentBlock::RedactedContent(bytes))) =
            replay(&part)
        else {
            panic!("opaque reasoning must remain an opaque block");
        };
        assert_eq!(bytes.as_ref(), &[0, 255, 1, 254]);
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
