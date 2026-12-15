//! An operator-declared sender; no platform/channel or credential is selected here.
use super::runtime_services::Binding;
use crate::{
    mcp::{Acting, ControllerServer},
    providers::OrgMaterial,
};
use async_trait::async_trait;
use base64::Engine as _;
use everruns_contracts::{
    runtime::{
        conversation::{ConversationSender, ConversationSenderExt, OutgoingFile},
        events::ConversationDelivery,
        mcp_conversation::{
            ConversationFile, ConversationReply, ConversationRequest, SEND_CONVERSATION_TOOL,
        },
        tools::ToolExecutionResult,
    },
    typed_id::{MessageId, SessionId},
};
use everruns_core::host::HostBackends;
use std::sync::{Arc, Weak};
struct Sender {
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    binding: Binding,
}
#[async_trait]
impl ConversationSender for Sender {
    async fn send(
        &self,
        text: &str,
        files: &[OutgoingFile],
        input: MessageId,
        call: &str,
        reply_to: Option<&str>,
    ) -> Result<Option<ConversationDelivery>, ToolExecutionResult> {
        let request = ConversationRequest {
            text: text.into(),
            tool_call_id: call.into(),
            reply_to: reply_to.map(str::to_owned),
            files: files
                .iter()
                .map(|f| ConversationFile {
                    filename: f.filename.clone(),
                    content_base64: base64::engine::general_purpose::STANDARD.encode(&f.content),
                })
                .collect(),
        };
        request
            .decoded_files()
            .map_err(ToolExecutionResult::tool_error)?;
        let server = ControllerServer::acting(
            Some(&self.material),
            self.session,
            Acting::Message(input),
            &self.binding.name,
            &self.binding.url,
        )
        .ok_or_else(|| {
            ToolExecutionResult::internal_error_msg(
                "conversation sender requires its configured session-token signer",
            )
        })?;
        let body = serde_json::to_value(request)
            .map_err(|_| ToolExecutionResult::internal_error_msg("invalid conversation request"))?;
        let text = server.call_tool(SEND_CONVERSATION_TOOL, body).await.map_err(|_| {
            ToolExecutionResult::internal_error_msg(
                "Message delivery is uncertain: conversation service unavailable. Do not blindly resend.",
            )
        })?;
        let reply = serde_json::from_str::<ConversationReply>(&text).map_err(|_| {
            ToolExecutionResult::internal_error_msg(
                "Message delivery is uncertain: invalid conversation service response. Do not blindly resend.",
            )
        })?;
        match reply {
            ConversationReply::Delivered { delivery } => Ok(delivery),
            ConversationReply::Refused { message } => Err(ToolExecutionResult::tool_error(message)),
            ConversationReply::Uncertain { message } => {
                Err(ToolExecutionResult::internal_error_msg(format!(
                    "Message delivery is uncertain: {message}. Do not blindly resend."
                )))
            }
        }
    }
}
pub(super) fn attach(
    mut backends: HostBackends,
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    binding: Option<Binding>,
) -> HostBackends {
    let Some(binding) = binding else {
        return backends;
    };
    let sender = Arc::new(ConversationSenderExt(Arc::new(Sender {
        material,
        session,
        binding,
    })));
    let previous = backends.tool_context_extensions_factory.take();
    backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
        let mut e = previous
            .as_ref()
            .map(|f| f(org, session))
            .unwrap_or_default();
        e.insert(sender.clone());
        e
    }));
    backends
}
#[cfg(test)]
#[path = "runtime_conversation_tests.rs"]
mod tests;
