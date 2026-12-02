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
