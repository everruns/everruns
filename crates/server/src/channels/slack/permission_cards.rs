//! Slack permission cards: what a paused turn waits for a person to allow.
//!
//! Unlike `approvals` (the agent asking in its own words, answered by the next
//! message), the card states the platform's facts and a click answers the
//! request itself.
//!
//! # Who may click
//!
//! THREAT[TM-TOOL-066]: anyone who sees the card can click it, and the signed
//! callback proves which Slack user did. A yes counts only as the Everruns
//! user that Slack identity is linked to, and the permission rules decide
//! whether they may give it when the call runs. A no is taken from the
//! requester or a linked user: it lets nothing through, but it ends a request
//! somebody is waiting on.

use channelkit_slack::{SlackButton, SlackCard};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::execution_api::{ToolApprovalAnswer, ToolApprovalDecision};
use everruns_contracts::permissions::{PermissionOption, PermissionScope};
use everruns_contracts::runtime::channel::PermissionPrompt;
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};

use super::events::SlackState;
use crate::api::tool_approvals::{
    ApprovalOutcome, ApprovalResolveError, ApprovalServices, pending_tool_approvals,
    resolve_tool_approvals, validate_decisions,
};

/// Every button of a permission card; the rest of the id keeps them apart.
pub(crate) const PERMISSION_ACTION_PREFIX: &str = "everruns_permission_";
const MAX_VALUE_BYTES: usize = 2000;
const MAX_TEXT_CHARS: usize = 3000;
/// Slack draws at most five buttons on a card; one is the no.
const MAX_CHOICES: usize = 4;

/// What a button answers, round-tripped through Slack under its signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PermissionBinding {
    #[serde(rename = "s")]
    pub session_id: String,
    #[serde(rename = "r")]
    pub request_id: String,
    /// What a yes allows and for how long; a no when absent.
    #[serde(default, rename = "a", skip_serializing_if = "Option::is_none")]
    pub allow: Option<(String, PermissionScope)>,
    /// What the card asked, to keep on it once it is answered.
    #[serde(rename = "t")]
    pub title: String,
    /// The Slack user the agent is working for.
    #[serde(default, rename = "u", skip_serializing_if = "Option::is_none")]
    pub requester: Option<String>,
    /// Only the requester sees the card.
    #[serde(default, rename = "p", skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

/// The card, or `None` when it does not fit and the console has to do.
pub(crate) fn permission_card(
    session_id: SessionId,
    prompt: &PermissionPrompt,
    requester: Option<&str>,
    private: bool,
) -> Option<SlackCard> {
    let title: String = prompt.text().lines().next()?.chars().take(200).collect();
    let binding = |allow| PermissionBinding {
        session_id: session_id.to_string(),
        request_id: prompt.request_id.clone(),
        allow,
        title: title.clone(),
        requester: requester.map(str::to_string),
        private,
    };
    let choices = choices(prompt, MAX_CHOICES)?;
    let mut actions = Vec::new();
    for (index, (label, allow)) in choices.into_iter().enumerate() {
        actions.push(button(index, &label, &binding(Some(allow)))?);
    }
    actions.push(button(actions.len(), "Don't allow", &binding(None))?);
    let mut text: String = prompt.text();
    if text.chars().count() > MAX_TEXT_CHARS {
        // Slack's limit for one text. Say so: it may be what they allow.
        const CUT: &str = "\n[The rest does not fit here]";
        text = text.chars().take(MAX_TEXT_CHARS - CUT.len()).collect();
        text.push_str(CUT);
    }
    Some(SlackCard {
        title: Some("Permission needed".into()),
        text,
        actions,
    })
}

/// What a person may answer yes to, with each button's label; `None` when the
/// request offers nothing.
pub(super) fn choices(
    prompt: &PermissionPrompt,
    most: usize,
) -> Option<Vec<(String, (String, PermissionScope))>> {
    let options = &prompt.request.options;
    let single = options.first()?;
    let mut choices: Vec<_> = single
        .scopes
        .iter()
        .map(|scope| {
            (
                scope_label(*scope).to_string(),
                (single.permission.clone(), *scope),
            )
        })
        .collect();
    // Wider choices come after the single action, for this chat only: a
    // longer one is worth reading on the full card.
    choices.extend(options.iter().skip(1).filter_map(group_choice));
    choices.truncate(most);
    Some(choices)
}

fn group_choice(option: &PermissionOption) -> Option<(String, (String, PermissionScope))> {
    option.scopes.contains(&PermissionScope::Chat).then(|| {
        let title: String = option.title.chars().take(40).collect();
        (
            format!("Allow \"{title}\" in this chat"),
            (option.permission.clone(), PermissionScope::Chat),
        )
    })
}

fn button(index: usize, label: &str, binding: &PermissionBinding) -> Option<SlackButton> {
    let value = serde_json::to_string(binding).ok()?;
    (value.len() <= MAX_VALUE_BYTES).then(|| SlackButton {
        action_id: format!("{PERMISSION_ACTION_PREFIX}{index}"),
        label: label.chars().take(75).collect(),
        value: Some(value),
        url: None,
    })
}

fn scope_label(scope: PermissionScope) -> &'static str {
    match scope {
        PermissionScope::Once => "Allow once",
        PermissionScope::Chat => "Allow in this chat",
        PermissionScope::Always => "Always allow",
    }
}

/// What an answer said, for the message that keeps it.
pub(super) fn said(allow: Option<PermissionScope>) -> &'static str {
    match allow {
        None => "Not allowed",
        Some(PermissionScope::Once) => "Allowed once",
        Some(PermissionScope::Chat) => "Allowed in this chat",
        Some(PermissionScope::Always) => "Always allowed",
    }
}

/// How the card reads once answered.
fn resolution(binding: &PermissionBinding, by: &str) -> String {
    let said = said(binding.allow.as_ref().map(|(_, scope)| *scope));
    format!("{}\n{said} by {by}", binding.title)
}

/// Record a click. `Ok` is the text the answered card keeps; `Err` is said
/// to the clicker alone, with the card left as it is.
pub(crate) async fn answer(
    state: &SlackState,
    org_id: i64,
    session: SessionId,
    binding: &PermissionBinding,
    clicker: &str,
) -> Result<String, String> {
    let failed = |error: anyhow::Error| {
        tracing::error!(%session, error = %error.with_causes(), "could not answer a permission request from Slack");
        "Something went wrong on our side. Try again, or answer in Everruns.".to_string()
    };
    let pool = state.db.pool();
    let actor = crate::domains::roles::store::user_by_binding(pool, org_id, "slack", clicker)
        .await
        .map_err(failed)?;
    let (users, name) = match actor {
        Some(actor) => (
            crate::domains::permissions::store::users_of(pool, org_id, actor)
                .await
                .map_err(failed)?,
            crate::domains::roles::store::active_user(pool, org_id, actor)
                .await
                .map_err(failed)?
                .map(|(name, _)| name),
        ),
        None => (Vec::new(), None),
    };
    let requester = binding.requester.as_deref() == Some(clicker);
    if users.is_empty() && (binding.allow.is_some() || !requester) {
        return Err(
            "To allow this, link your Slack account to your Everruns account in the \
                    console's account settings, then click again."
                .into(),
        );
    }
    let pending = pending_tool_approvals(&state.db, session)
        .await
        .map_err(failed)?;
    let Some(asked) = pending
        .iter()
        .find(|approval| approval.request_call_id == binding.request_id)
    else {
        return Err("This request is no longer pending.".into());
    };
    // Somebody with several logins answers as the one the request names.
    let people = asked
        .request
        .permission
        .as_ref()
        .map(|request| request.approvers.people.clone())
        .unwrap_or_default();
    let approver = users
        .iter()
        .find(|user| people.contains(&user.to_string()))
        .or(users.first())
        .copied();
    let mut answer = ToolApprovalAnswer::new(
        binding.request_id.clone(),
        match binding.allow {
            Some(_) => ToolApprovalDecision::Allow,
            None => ToolApprovalDecision::Reject,
        },
    );
    if let Some((permission, scope)) = &binding.allow {
        answer.permission = Some(permission.clone());
        answer.scope = Some(*scope);
    }
    let answers = [answer];
    let outcomes = validate_decisions(&pending, &answers, chrono::Utc::now()).map_err(refusal)?;
    resolve_tool_approvals(
        &ApprovalServices {
            db: &state.db,
            event_service: &state.event_service,
            runner: state.message_service.runner(),
            credential_authorizer: None,
            approver,
            answers: &answers,
            partial: true,
        },
        org_id,
        session,
        &pending,
        &outcomes,
        ApprovalOutcome::NotApproved,
        "slack_permission",
    )
    .await
    .map_err(refusal)?;
    Ok(resolution(
        binding,
        name.as_deref().unwrap_or("the person who asked"),
    ))
}

/// Why an answer was not taken, for the person who gave it.
fn refusal(error: ApprovalResolveError) -> String {
    match error {
        ApprovalResolveError::Invalid(reason) => reason,
        ApprovalResolveError::Internal(error) => {
            tracing::error!(error = %error.with_causes(), "could not record a Slack permission answer");
            "Something went wrong on our side. Try again, or answer in Everruns.".into()
        }
        ApprovalResolveError::NotWaiting(_)
        | ApprovalResolveError::NotFound(_)
        | ApprovalResolveError::AlreadyResolved
        | ApprovalResolveError::Expired => "This request is no longer pending.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::permissions::PermissionRequest;
    use serde_json::json;

    fn prompt(scopes: serde_json::Value) -> PermissionPrompt {
        let request: PermissionRequest = serde_json::from_value(json!({
            "permission": "github.pull_request.merge",
            "title": "Merge pull requests",
            "target": {"type": "github_repository", "id": "acme/web"},
            "requested_for": "Ann",
            "reason": "CI is green",
            "options": [
                {"permission": "github.pull_request.merge", "title": "Merge pull requests",
                 "includes": ["github.pull_request.merge"], "scopes": scopes},
                {"permission": "acme.group", "title": "Everything here",
                 "includes": ["a", "b"], "scopes": ["chat", "always"]}
            ]
        }))
        .unwrap();
        PermissionPrompt {
            request_id: "call_1".into(),
            tool: "merge".into(),
            request,
        }
    }

    #[test]
    fn a_card_states_the_facts_and_offers_only_what_was_asked() {
        let session = SessionId::new();
        let card =
            permission_card(session, &prompt(json!(["once", "chat"])), Some("U1"), false).unwrap();
        assert!(card.text.starts_with("Merge pull requests on acme/web"));
        assert!(card.text.contains("Asked for by: Ann"));
        assert!(card.text.contains("The agent says: CI is green"));
        let labels: Vec<_> = card.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Allow once",
                "Allow in this chat",
                "Allow \"Everything here\" in this chat",
                "Don't allow"
            ]
        );
        let binding: PermissionBinding =
            serde_json::from_str(card.actions[1].value.as_deref().unwrap()).unwrap();
        assert_eq!(
            binding.allow,
            Some(("github.pull_request.merge".into(), PermissionScope::Chat))
        );
        assert_eq!(binding.session_id, session.to_string());
        let no: PermissionBinding =
            serde_json::from_str(card.actions[3].value.as_deref().unwrap()).unwrap();
        assert_eq!(no.allow, None);
        assert_eq!(
            resolution(&binding, "Ann"),
            "Merge pull requests on acme/web\nAllowed in this chat by Ann"
        );
    }

    #[test]
    fn a_card_never_has_more_buttons_than_slack_draws() {
        let card = permission_card(
            SessionId::new(),
            &prompt(json!(["once", "chat", "always"])),
            None,
            false,
        )
        .unwrap();
        assert_eq!(card.actions.len(), 5);
        assert_eq!(card.actions[4].label, "Don't allow");
    }
}
