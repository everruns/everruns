//! Slack approvals: the card, the click, and who may click it (EVE-1025).
//!
//! # Reuse soft approval
//!
//! The `soft_approval` capability already pauses a turn: `request_approval` is
//! a real tool call, the model ends its turn on it, and the pause is answered by
//! *the user's next message*. Slack does not need the synthetic-tool-call
//! variant of pause-and-consent that `setup_connection` and `url_elicitation`
//! use, because there is nothing to pause — the turn is already over.
//!
//! So a Slack approval is two small pieces bolted onto machinery that exists:
//!
//! 1. When a `request_approval` call completes in a Slack thread, the delivery
//!    adapter renders it as Block Kit buttons instead of leaving the thread
//!    holding a bare question.
//! 2. A click becomes the next user message on that session. The turn resumes
//!    exactly as it would have if the person had typed "yes".
//!
//! That second point is what keeps attribution honest for free.
//! [`crate::domains::audit_logs::approval_listener`] resolves the approver from the
//! `input.message` event the API wrote, never from anything the model said. A
//! click posts a real message from a real Slack identity, so the audit row names
//! the person who clicked without approvals needing their own identity path.
//!
//! # Who may click
//!
//! The interactivity endpoint is unauthenticated in the same sense the events
//! endpoint is: Slack signs it, nothing else does. So a click must bind to
//! **both** the pending request and an identified Slack user, or anyone who can
//! see the channel can approve consequential work.
//!
//! The binding is carried in the button's `value`, which Slack echoes back
//! unchanged and covers with the same signature as the rest of the request. A
//! viewer cannot edit another person's button, and a forged POST does not
//! verify. The requester is stamped into the card at render time, so the check
//! at click time is an equality test rather than a lookup that could race the
//! session's state.
//!
//! The default is the requester alone, because it is the only policy that is
//! never surprising. `ApprovalPolicy` is where an allowlist or any-member
//! setting attaches.

use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use uuid::Uuid;

/// Claims follow the session's authority. A missing or unavailable v2 plane
/// never falls back to the unrelated v1 event log.
pub(crate) async fn claim_card(
    db: &std::sync::Arc<crate::storage::StorageBackend>,
    org_id: i64,
    session: SessionId,
    card_id: &str,
    turn_id: &str,
) -> anyhow::Result<bool> {
    // THREAT[TM-SLACK-004]: never consult a second authority after a failed claim.
    // Ownership is a per-session fact, not the cached organization routing hint.
    if db.dp_session_on_data_plane(&session.to_string()).await? {
        let plane =
            crate::domains::data_plane::session_plane::SessionPlane::of(db, org_id, session)
                .await?
                .ok_or_else(|| anyhow::anyhow!("channel approval authority unavailable"))?;
        plane.claim_channel_approval(card_id, turn_id).await
    } else {
        db.claim_slack_approval_card(session, card_id, turn_id)
            .await
    }
}

/// Session hint a Slack endpoint declares when it can draw approval cards.
///
/// Deliberately its own key rather than reusing `setup_connection`: a surface
/// that renders one card does not necessarily render another, and Client Hints
/// states the cost of assuming otherwise — "pausing a turn on a card nobody
/// draws just burns the tool-result timeout."
pub const SLACK_APPROVAL_HINT: &str = "slack_approval";

/// Slack caps `action_id` and `value` at 255 and 2000 bytes.
///
/// The value carries the binding a click is authorized against, so it must not
/// be silently truncated into something that still parses. Anything over the
/// cap renders as a plain question instead of a card.
const MAX_ACTION_VALUE_BYTES: usize = 2000;

pub(crate) const APPROVE_ACTION_ID: &str = "everruns_approve";
pub(crate) const DECLINE_ACTION_ID: &str = "everruns_decline";

/// What the agent stopped in front of, read out of its `tool.completed` by the
/// shared channel runtime.
pub(crate) use everruns_core::channel::ApprovalPrompt;
pub(crate) use everruns_core::channel_runtime::approval_prompt;

/// The binding a click is checked against, round-tripped through Slack.
///
/// Carried in the button's `value`. Slack echoes it back unchanged and signs
/// the request that carries it, so this is trustworthy exactly as far as the
/// signature check is — which is the same trust the events endpoint already
/// runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ApprovalBinding {
    /// Unpredictable, single-use identity for this rendered card.
    #[serde(rename = "i")]
    pub card_id: String,
    /// Session the pending request belongs to.
    #[serde(rename = "s")]
    pub session_id: String,
    /// Slack user who asked, and the only one who may answer by default.
    #[serde(rename = "u")]
    pub requester: String,
    /// The turn the ask was raised in, as `request_approval` reported it.
    ///
    /// Carried so a click on a card from an earlier turn is recognisable as
    /// stale rather than answering whatever is pending now.
    #[serde(rename = "t", skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// What the card asked about.
    ///
    /// Carried rather than re-derived at click time, so the decision recorded
    /// names the action that was actually on screen. Re-reading it from the
    /// session could answer a *different* pause than the one clicked.
    #[serde(rename = "a")]
    pub action: String,
    /// Visibility is stamped into the signed card, not read from mutable config.
    #[serde(default, rename = "p", skip_serializing_if = "is_false")]
    pub private: bool,
    /// Original reply destination for new public and private cards. Older public
    /// cards omit it; private cards require it because ephemeral timestamps
    /// cannot identify the original conversation.
    #[serde(default, rename = "d", skip_serializing_if = "Option::is_none")]
    pub reply_destination: Option<(String, String)>,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl ApprovalBinding {
    /// Bind a freshly rendered card to its session, requester and turn.
    ///
    /// The card id is minted here rather than at the call site so that every
    /// rendered card is unpredictable and single-use *by construction*. It is
    /// the claim token `claim_slack_approval_card` consumes, so a second render
    /// path that forgot to mint a fresh one would hand two cards the same
    /// claim — which is the bug this whole binding exists to prevent.
    pub fn for_new_card(
        session_id: Uuid,
        requester: &str,
        turn_id: Option<String>,
        action: String,
    ) -> Self {
        Self {
            card_id: Uuid::now_v7().to_string(),
            session_id: SessionId::from_uuid(session_id).to_string(),
            requester: requester.to_string(),
            turn_id,
            action,
            private: false,
            reply_destination: None,
        }
    }
}

/// Who may answer an approval card.
///
/// Only the default is implemented. The other two are the shape the per-channel
/// setting will take, named here so the decision is visible rather than implied
/// by a missing branch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ApprovalPolicy {
    /// Only the Slack user whose message raised the request.
    #[default]
    Requester,
}

impl ApprovalPolicy {
    /// Whether `clicker` may answer a card bound to `binding`.
    pub fn allows(&self, binding: &ApprovalBinding, clicker: &str) -> bool {
        match self {
            // An empty requester would make the comparison vacuous and let
            // anyone in, so it refuses instead: a card we could not bind is a
            // card nobody may answer.
            Self::Requester => !binding.requester.is_empty() && binding.requester == clicker,
        }
    }

    /// Why a refusal happened, phrased for the person who clicked.
    pub fn refusal(&self, binding: &ApprovalBinding) -> String {
        match self {
            Self::Requester if binding.requester.is_empty() => {
                "This request cannot be approved from Slack because it is not bound to a requester."
                    .to_string()
            }
            Self::Requester => "Only the requester can answer this request.".to_string(),
        }
    }
}

/// A decision a click carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalDecision {
    Approved,
    Declined,
}

impl ApprovalDecision {
    pub fn from_action_id(action_id: &str) -> Option<Self> {
        match action_id {
            APPROVE_ACTION_ID => Some(Self::Approved),
            DECLINE_ACTION_ID => Some(Self::Declined),
            _ => None,
        }
    }

    /// The message posted into the session on the agent's behalf.
    ///
    /// Plain language on purpose. It becomes an ordinary user message, and the
    /// model reads it the same way it reads a typed "yes" — the whole point of
    /// answering through the existing path rather than a bespoke one.
    pub fn as_message(self, action: &str) -> String {
        match self {
            Self::Approved => format!("Approved: {action}"),
            Self::Declined => format!("Declined: {action}"),
        }
    }

    /// How the card reads once it has been answered. Channelkit renders card
    /// text as plain text, so Slack mention markup would show as a raw user ID.
    /// The only supported policy currently permits the requester to click.
    pub fn as_resolution(self) -> &'static str {
        match self {
            Self::Approved => "Approved by the requester",
            Self::Declined => "Declined by the requester",
        }
    }
}

/// Whether a session's hints say it can render an approval card.
///
/// Absent or false is the documented degradation, not a gap: the ask still
/// reaches the thread as prose and the human answers in prose, which is exactly
/// today's behaviour.
pub(crate) fn approvals_enabled(hints: Option<&Value>) -> bool {
    hint_is_set(hints.and_then(|hints| hints.get(SLACK_APPROVAL_HINT)))
}

fn hint_is_set(hint: Option<&Value>) -> bool {
    hint.and_then(Value::as_bool).unwrap_or(false)
}

/// Keep authorization values in the host; Channelkit owns native rendering.
pub(crate) fn build_approval_card(
    request: &ApprovalPrompt,
    binding: &ApprovalBinding,
) -> Option<channelkit_slack::SlackCard> {
    let value = serde_json::to_string(binding).ok()?;
    let text = request.text();
    if value.len() > MAX_ACTION_VALUE_BYTES || text.chars().count() > 3000 {
        return None;
    }
    Some(channelkit_slack::SlackCard {
        // Not a permission: the agent asks in its own words, and a yes lets
        // nothing through that its permissions would stop.
        title: Some("Checking with you".into()),
        text,
        actions: [
            (APPROVE_ACTION_ID, "Approve"),
            (DECLINE_ACTION_ID, "Decline"),
        ]
        .into_iter()
        .map(|(id, label)| channelkit_slack::SlackButton {
            action_id: id.into(),
            label: label.into(),
            value: Some(value.clone()),
            url: None,
        })
        .collect(),
    })
}

/// Build the Block Kit blocks for an approval card.
///
/// Returns `None` when the binding will not fit in a button value, which is the
/// one case where a card would render buttons that cannot be authorized. The
/// caller falls back to posting the question as text, which is exactly the
/// no-hint behaviour: the model asks, the human answers in prose.
#[cfg(test)]
pub(crate) fn build_approval_blocks(
    request: &ApprovalPrompt,
    binding: &ApprovalBinding,
) -> Option<Value> {
    let value = serde_json::to_string(binding).ok()?;
    if value.len() > MAX_ACTION_VALUE_BYTES {
        return None;
    }

    let mut text = format!("*Checking with you*\n{}", request.action);
    if let Some(question) = &request.question {
        text.push_str("\n\n");
        text.push_str(question);
    }

    let mut blocks = json!([
        {
            "type": "section",
            "text": { "type": "mrkdwn", "text": text }
        },
        {
            "type": "actions",
            "elements": [
                {
                    "type": "button",
                    "action_id": APPROVE_ACTION_ID,
                    "style": "primary",
                    "text": { "type": "plain_text", "text": "Approve" },
                    "value": value,
                },
                {
                    "type": "button",
                    "action_id": DECLINE_ACTION_ID,
                    "style": "danger",
                    "text": { "type": "plain_text", "text": "Decline" },
                    "value": value,
                }
            ]
        }
    ]);
    if binding.private {
        blocks.as_array_mut()?.push(json!({
            "type": "context",
            "elements": [{"type": "plain_text", "text": "Only you can see this approval. If it disappears, open the session in Everruns to answer the pending request."}],
        }));
    }
    Some(blocks)
}

/// Replacement blocks for a card that has been answered.
///
/// Answering rewrites the message rather than posting beside it, which is what
/// makes a second click harmless: the buttons are gone, so there is nothing
/// left to click, and the thread reads as a decision rather than as a question
/// with an answer somewhere below it.
#[cfg(test)]
pub(crate) fn build_resolved_blocks(request: &ApprovalPrompt, resolution: &str) -> Value {
    json!([
        {
            "type": "section",
            "text": {
                "type": "mrkdwn",
                "text": format!("*Checking with you*\n{}", request.action)
            }
        },
        {
            "type": "context",
            "elements": [{ "type": "mrkdwn", "text": resolution }]
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> ApprovalBinding {
        ApprovalBinding {
            card_id: "0199-card-id".to_string(),
            session_id: "session_1".to_string(),
            requester: "U_REQUESTER".to_string(),
            turn_id: Some("turn_1".to_string()),
            action: "delete the staging database".to_string(),
            private: false,
            reply_destination: None,
        }
    }

    #[test]
    fn the_requester_may_answer() {
        assert!(ApprovalPolicy::Requester.allows(&binding(), "U_REQUESTER"));
    }

    /// The core authorization guarantee: seeing the channel is not approving.
    #[test]
    fn a_bystander_may_not_answer() {
        assert!(!ApprovalPolicy::Requester.allows(&binding(), "U_SOMEONE_ELSE"));
        let refusal = ApprovalPolicy::Requester.refusal(&binding());
        assert_eq!(refusal, "Only the requester can answer this request.");
    }

    /// An unbound card must fail closed rather than let the empty string match
    /// an empty clicker id.
    #[test]
    fn an_unbound_card_may_not_be_answered_by_anyone() {
        let unbound = ApprovalBinding {
            requester: String::new(),
            ..binding()
        };
        assert!(!ApprovalPolicy::Requester.allows(&unbound, ""));
        assert!(!ApprovalPolicy::Requester.allows(&unbound, "U_ANYONE"));
    }

    #[test]
    fn the_binding_round_trips_through_a_button_value() {
        let blocks = build_approval_blocks(
            &ApprovalPrompt {
                action: "delete the staging database".to_string(),
                question: None,
                turn_id: None,
            },
            &binding(),
        )
        .expect("a small binding fits");

        let value = blocks[1]["elements"][0]["value"]
            .as_str()
            .expect("the button carries a value");
        let decoded: ApprovalBinding =
            serde_json::from_str(value).expect("the value is the binding");
        assert_eq!(decoded, binding());
    }

    /// A binding that will not fit cannot be authorized on the way back, so no
    /// card is drawn and the caller degrades to prose.
    #[test]
    fn an_oversized_binding_draws_no_card() {
        let oversized = ApprovalBinding {
            session_id: "s".repeat(MAX_ACTION_VALUE_BYTES + 1),
            ..binding()
        };
        assert!(
            build_approval_blocks(
                &ApprovalPrompt {
                    action: "x".to_string(),
                    question: None,
                    turn_id: None,
                },
                &oversized,
            )
            .is_none()
        );
    }

    #[test]
    fn both_buttons_are_offered_and_map_to_decisions() {
        let blocks = build_approval_blocks(
            &ApprovalPrompt {
                action: "x".to_string(),
                question: None,
                turn_id: None,
            },
            &binding(),
        )
        .expect("blocks");
        let elements = blocks[1]["elements"].as_array().expect("two buttons");
        assert_eq!(elements.len(), 2);

        assert_eq!(
            ApprovalDecision::from_action_id(elements[0]["action_id"].as_str().unwrap()),
            Some(ApprovalDecision::Approved)
        );
        assert_eq!(
            ApprovalDecision::from_action_id(elements[1]["action_id"].as_str().unwrap()),
            Some(ApprovalDecision::Declined)
        );
        assert_eq!(ApprovalDecision::from_action_id("something_else"), None);
    }

    /// A decision becomes an ordinary user message, because that is what the
    /// existing pause is answered by.
    #[test]
    fn a_decision_reads_as_a_plain_answer() {
        assert_eq!(
            ApprovalDecision::Approved.as_message("delete the staging database"),
            "Approved: delete the staging database"
        );
        assert_eq!(
            ApprovalDecision::Declined.as_message("delete the staging database"),
            "Declined: delete the staging database"
        );
    }

    /// The answered card keeps the ask and drops the buttons, so a second click
    /// has nothing to hit.
    #[test]
    fn an_answered_card_has_no_buttons_left() {
        let request = ApprovalPrompt {
            action: "delete the staging database".to_string(),
            question: Some("Go ahead?".to_string()),
            turn_id: None,
        };
        let resolved = build_resolved_blocks(&request, ApprovalDecision::Approved.as_resolution());
        let rendered = resolved.to_string();
        assert!(rendered.contains("delete the staging database"));
        assert!(rendered.contains("Approved by the requester"));
        assert!(
            !rendered.contains(APPROVE_ACTION_ID) && !rendered.contains(DECLINE_ACTION_ID),
            "an answered card must not keep its buttons: {rendered}"
        );
    }

    #[test]
    fn the_hint_gates_the_card() {
        assert!(approvals_enabled(Some(
            &json!({ SLACK_APPROVAL_HINT: true })
        )));
        assert!(!approvals_enabled(Some(
            &json!({ SLACK_APPROVAL_HINT: false })
        )));
        assert!(!approvals_enabled(Some(
            &json!({ "setup_connection": true })
        )));
        assert!(!approvals_enabled(Some(&json!({}))));
        assert!(!approvals_enabled(None));
    }
}
