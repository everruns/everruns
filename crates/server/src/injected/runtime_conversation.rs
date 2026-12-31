//! CP-owned external conversation delivery. The fixed action reuses current
//! endpoint/actor checks and signed-input thread/reply resolution; no bot key leaves CP.
use super::{
    InjectedCapabilities,
    hosted::{Calls, HostedService},
};
use crate::{
    domains::data_plane::calls::{Answer, SLACK_ACTION},
    storage::StorageBackend,
};
use anyhow::Result;
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::{
    runtime::{
        capabilities::{
            DeclarativeCapabilityDefinition,
            injected::{
                InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames,
            },
        },
        mcp_conversation::{ConversationReply, ConversationRequest, SEND_CONVERSATION_TOOL},
        mcp_saved_scripts::RuntimeServices,
    },
    slack_action::{SlackAction, SlackActionError, SlackActionOutcome, SlackFile},
    tools::ToolExecutionResult,
    typed_id::{MessageId, OrgId, SessionId},
};
use everruns_core::{
    mcp::injected_server::{InjectedCapabilityService, VerifiedSession},
    tool_context::ToolContext,
    tools::Tool,
};
use serde_json::{Value, json};
use std::sync::Arc;
pub(super) const NAME: &str = "runtime_conversation";
struct Send {
    calls: Calls,
    db: Arc<StorageBackend>,
    org: OrgId,
    session: SessionId,
    input: Option<MessageId>,
    actor: Option<String>,
}
impl Send {
    async fn deliver(&self, args: Value) -> Result<ConversationReply> {
        let body: ConversationRequest = match serde_json::from_value(args) {
            Ok(body) => body,
            Err(_) => {
                return Ok(ConversationReply::Refused {
                    message: "Invalid conversation delivery request".into(),
                });
            }
        };
        let files = match body.decoded_files() {
            Ok(files) => files,
            Err(message) => return Ok(ConversationReply::Refused { message }),
        };
        let Some(input) = self.input else {
            return Ok(ConversationReply::Refused {
                message: "Conversation delivery requires a signed admitted input".into(),
            });
        };
        let internal = everruns_core::organization::org_internal_id_from_public(self.org);
        let placement = self
            .db
            .dp_org(internal)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session has no active data plane"))?;
        anyhow::ensure!(
            self.db
                .dp_runtime_protocol_floor(&placement.data_plane_id)
                .await?
                >= 5,
            "conversation delivery awaits finalized protocol5 provenance"
        );
        let action = SlackAction::PostMessage {
            input_message_id: input.to_string(),
            tool_call_id: body.tool_call_id,
            text: body.text,
            files: files
                .into_iter()
                .map(|(filename, content)| SlackFile { filename, content })
                .collect(),
            reply_to: body.reply_to.clone(),
        };
        let mut params = json!({"session_id":self.session.to_string(),"input_message_id":input.uuid().to_string(),"action":action});
        if let Some(actor) = &self.actor {
            params["acting_user"] = json!(actor);
        }
        match self.calls.answer(self.org, SLACK_ACTION, params).await? {
            Answer::Value(value) => {
                if let Some(error) = value.get("error") {
                    let error: SlackActionError = serde_json::from_value(error.clone())?;
                    if matches!(error, SlackActionError::NoSlackSession) && body.reply_to.is_none()
                    {
                        let row = self
                            .db
                            .get_session(internal, self.session)
                            .await?
                            .ok_or_else(|| anyhow::anyhow!("session not found"))?;
                        if row.channel_id.is_none() {
                            return Ok(ConversationReply::Delivered { delivery: None });
                        }
                    }
                    return Ok(
                        if error.is_tool_error()
                            || matches!(error, SlackActionError::NoSlackSession)
                        {
                            ConversationReply::Refused {
                                message: error.to_string(),
                            }
                        } else {
                            ConversationReply::Uncertain {
                                message: error.to_string(),
                            }
                        },
                    );
                }
                match serde_json::from_value::<SlackActionOutcome>(value["outcome"].clone())? {
                    SlackActionOutcome::MessagePosted { channel, timestamp } => {
                        Ok(ConversationReply::Delivered {
                            delivery: Some(everruns_core::events::ConversationDelivery {
                                platform: "slack".into(),
                                channel,
                                message_ref: timestamp,
                            }),
                        })
                    }
                    _ => Ok(ConversationReply::Uncertain {
                        message: "unexpected delivery receipt".into(),
                    }),
                }
            }
            Answer::Error { message, .. } => Ok(ConversationReply::Uncertain { message }),
        }
    }
}
#[async_trait]
impl Tool for Send {
    fn name(&self) -> &str {
        SEND_CONVERSATION_TOOL
    }
    fn description(&self) -> &str {
        "Send to this session's authorized conversation."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn runtime_only(&self) -> bool {
        true
    }
    async fn execute(&self, args: Value) -> ToolExecutionResult {
        let reply = match self.deliver(args).await {
            Ok(reply) => reply,
            Err(error) => {
                tracing::warn!(error = %error.with_causes(),"conversation delivery unavailable");
                ConversationReply::Uncertain{message:"Conversation delivery unavailable; verify finalized runtime and admitted input.".into()}
            }
        };
        ToolExecutionResult::success(Value::String(
            serde_json::to_string(&reply).unwrap_or_default(),
        ))
    }
}
pub(super) struct Service {
    definition: InjectedCapabilityDefinition,
    calls: Calls,
    db: Arc<StorageBackend>,
}
pub(super) fn service(base: &str, calls: Calls, db: Arc<StorageBackend>) -> Service {
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                description: "Host conversation delivery".into(),
                runtime_services: RuntimeServices {
                    conversation_sender: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            server: InjectedServer {
                url: InjectedCapabilities::url_for(base, NAME),
                tool_timeout_ms: None,
            },
            attach: InjectedAttach::Always,
            match_labels: Default::default(),
            tools: InjectedToolNames::Native,
        },
        calls,
        db,
    }
}
#[async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, v: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let org = HostedService::org(v)?;
        let input = v.claims.turn().and_then(|s| {
            s.parse()
                .ok()
                .or_else(|| uuid::Uuid::parse_str(s).ok().map(MessageId::from_uuid))
        });
        Ok(vec![Box::new(Send {
            calls: self.calls.clone(),
            db: self.db.clone(),
            org,
            session: SessionId::from_uuid(v.session_id),
            input,
            actor: v.claims.act.as_ref().map(|a| a.sub.clone()),
        })])
    }
    async fn tool_context(&self, v: &VerifiedSession) -> Result<ToolContext> {
        Ok(
            ToolContext::new(SessionId::from_uuid(v.session_id))
                .with_org_id(HostedService::org(v)?),
        )
    }
}
