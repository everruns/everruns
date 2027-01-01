//! Approvals and permissions answered by the person in the ACP client.
//!
//! Decision: silence is a no. A client that errors, disconnects or answers
//! with an option it was not offered refuses the call.

use agent_client_protocol::v1::schema::{
    PermissionOption as Choice, PermissionOptionKind, RequestPermissionOutcome,
    RequestPermissionRequest,
};
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;

use super::bridge::tool_kind;
use super::client::PeerLink;
use super::protocol::{self, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields};
use crate::approval::{ApprovalDecision, ToolApprover};
use crate::permissions::{Answer, Approver, PermissionDetail, PermissionRequest, PermissionScope};
use crate::{SessionId, ToolCall, ToolDefinition};

/// Asks the person using the client before a tool runs.
///
/// Give it to [`AgentBuilder::approver`](crate::AgentBuilder::approver) for
/// tools that need approval, and to
/// [`AgentBuilder::permission_approver`](crate::AgentBuilder::permission_approver)
/// for tools that declare a permission. Get one from
/// [`OpenSession::approver`](super::OpenSession::approver).
#[derive(Clone)]
pub struct AcpApprover {
    pub(super) link: PeerLink,
}

impl std::fmt::Debug for AcpApprover {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AcpApprover")
    }
}

/// One question to the person.
pub(super) struct Question {
    pub title: String,
    pub description: Option<String>,
    pub call: ToolCall,
    pub choices: Vec<Choice>,
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reply {
    Chose(String),
    Cancelled,
    Unavailable,
}

impl AcpApprover {
    async fn put(&self, session_id: SessionId, question: Question) -> Reply {
        let session_id = session_id.to_string();
        let offered: Vec<String> = question
            .choices
            .iter()
            .map(|choice| choice.option_id.to_string())
            .collect();
        let reply = match &self.link {
            PeerLink::V1(connection) => {
                let request = v1_request(&session_id, question);
                match connection.send_request(request).block_task().await {
                    Ok(response) => match response.outcome {
                        RequestPermissionOutcome::Selected(selected) => {
                            Reply::Chose(selected.option_id.to_string())
                        }
                        RequestPermissionOutcome::Cancelled => Reply::Cancelled,
                        _ => Reply::Unavailable,
                    },
                    Err(error) => {
                        tracing::warn!(error = %error.with_causes(), "acp: the client did not answer a permission request");
                        Reply::Unavailable
                    }
                }
            }
            #[cfg(feature = "acp-v2")]
            PeerLink::V2(link) => link.request_permission(&session_id, question).await,
        };
        match reply {
            Reply::Chose(id) if !offered.contains(&id) => {
                tracing::warn!(%id, "acp: the client chose an option it was not offered");
                Reply::Unavailable
            }
            reply => reply,
        }
    }
}

fn v1_request(session_id: &str, question: Question) -> RequestPermissionRequest {
    let mut fields = ToolCallUpdateFields::new()
        .title(question.title)
        .kind(tool_kind(&question.call.name))
        .status(ToolCallStatus::Pending)
        .raw_input(question.call.arguments);
    if let Some(description) = question.description {
        fields = fields.content(vec![protocol::content(description)]);
    }
    RequestPermissionRequest::new(
        session_id.to_string(),
        ToolCallUpdate::new(question.call.id, fields),
        question.choices,
    )
}

const ALLOW: &str = "allow";
const ALLOW_ALWAYS: &str = "allow_always";
const REJECT: &str = "reject";
const REJECT_ALWAYS: &str = "reject_always";

#[async_trait]
impl ToolApprover for AcpApprover {
    async fn approve(
        &self,
        session_id: SessionId,
        call: &ToolCall,
        definition: &ToolDefinition,
    ) -> ApprovalDecision {
        let name = definition.display_name().unwrap_or(&call.name);
        let question = Question {
            title: format!("Run {name}"),
            description: None,
            call: call.clone(),
            choices: vec![
                Choice::new(ALLOW, "Allow once", PermissionOptionKind::AllowOnce),
                Choice::new(
                    ALLOW_ALWAYS,
                    format!("Allow {name} for this session"),
                    PermissionOptionKind::AllowAlways,
                ),
                Choice::new(REJECT, "Reject", PermissionOptionKind::RejectOnce),
                Choice::new(
                    REJECT_ALWAYS,
                    format!("Reject {name} for this session"),
                    PermissionOptionKind::RejectAlways,
                ),
            ],
        };
        match self.put(session_id, question).await {
            Reply::Chose(id) if id == ALLOW => ApprovalDecision::Allow,
            Reply::Chose(id) if id == ALLOW_ALWAYS => ApprovalDecision::AllowAlways,
            Reply::Chose(id) if id == REJECT_ALWAYS => ApprovalDecision::RejectAlways,
            Reply::Chose(_) => ApprovalDecision::Reject,
            Reply::Cancelled => ApprovalDecision::Cancelled,
            Reply::Unavailable => ApprovalDecision::Unavailable,
        }
    }
}

#[async_trait]
impl Approver for AcpApprover {
    async fn ask(
        &self,
        session_id: SessionId,
        request: &PermissionRequest,
        call: &ToolCall,
    ) -> Answer {
        let (mut choices, answers) = permission_choices(request);
        choices.push(Choice::new(
            REJECT,
            "Don't allow",
            PermissionOptionKind::RejectOnce,
        ));
        let title = match &request.target {
            Some(target) => format!("{}: {}", request.title, target.id),
            None => request.title.clone(),
        };
        let question = Question {
            title,
            description: permission_description(request),
            call: call.clone(),
            choices,
        };
        match self.put(session_id, question).await {
            Reply::Chose(id) => answers
                .into_iter()
                .find(|(offered, _)| *offered == id)
                .map_or_else(Answer::deny, |(_, answer)| answer),
            Reply::Cancelled => Answer::deny(),
            Reply::Unavailable => Answer::deny_with("Nobody answered the permission request."),
        }
    }
}

/// One choice for every option and duration the request offers, with the
/// answer it stands for.
fn permission_choices(request: &PermissionRequest) -> (Vec<Choice>, Vec<(String, Answer)>) {
    let mut choices = Vec::new();
    let mut answers = Vec::new();
    for (index, option) in request.options.iter().enumerate() {
        for scope in &option.scopes {
            let (duration, kind) = match scope {
                PermissionScope::Once => ("once", PermissionOptionKind::AllowOnce),
                PermissionScope::Chat => ("for this session", PermissionOptionKind::AllowAlways),
                PermissionScope::Always => ("always", PermissionOptionKind::AllowAlways),
            };
            let id = format!("allow_{index}_{}", scope.as_str());
            // With one option the request's title already names it.
            let name = if request.options.len() == 1 {
                format!("Allow {duration}")
            } else {
                format!("Allow {duration}: {}", option.title)
            };
            choices.push(Choice::new(id.clone(), name, kind));
            answers.push((id, Answer::allow_group(option.permission.clone(), *scope)));
        }
    }
    (choices, answers)
}

fn permission_description(request: &PermissionRequest) -> Option<String> {
    let mut parts: Vec<String> = request.details.iter().map(detail_text).collect();
    if let Some(reason) = &request.reason {
        // The agent's own words, marked as such: a person must not read them
        // as a fact from the application.
        parts.push(format!("The agent says: {reason}"));
    }
    parts.retain(|part| !part.trim().is_empty());
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn detail_text(detail: &PermissionDetail) -> String {
    match detail {
        PermissionDetail::Fields { fields } => fields
            .iter()
            .map(|field| format!("{}: {}", field.label, field.value))
            .collect::<Vec<_>>()
            .join("\n"),
        PermissionDetail::Text { text } => text.clone(),
        PermissionDetail::List { title, items } => title
            .iter()
            .cloned()
            .chain(items.iter().map(|item| format!("- {item}")))
            .collect::<Vec<_>>()
            .join("\n"),
        PermissionDetail::Table { columns, rows } => std::iter::once(columns)
            .chain(rows)
            .map(|row| row.join(" | "))
            .collect::<Vec<_>>()
            .join("\n"),
        PermissionDetail::Diff { path, diff } => {
            let path = path.as_deref().unwrap_or("Change");
            format!("{path}\n{diff}")
        }
        PermissionDetail::Image { url, alt } => format!("{alt}: {url}"),
        PermissionDetail::File { path, name } => name.as_ref().unwrap_or(path).clone(),
        PermissionDetail::Link { url, label } => format!("{label}: {url}"),
    }
}
