//! Client interaction policy for an entire tool batch. A hard approval
//! holds the batch even if the caller cannot render any question cards.
use super::ActOutcome;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActDecision {
    Blocked,
    Complete,
    Park,
    AnswerDefaults,
    Continue,
}

/// The client interactions the host can resolve for this tool batch.
#[derive(Debug, Clone, Default)]
pub struct InteractionPolicy {
    pub setup_connection_hint_enabled: bool,
    pub url_elicitation_hint_enabled: bool,
    pub ask_user_hint_enabled: bool,
    /// The `ask_user` calls the act left pending, as `(tool_call_id,
    /// arguments)`. Carried here rather than on [`ActOutcome`], which is `Copy`
    /// and cannot hold them. Empty unless the act paused on `ask_user`.
    pub ask_user_calls: Vec<(String, serde_json::Value)>,
}

impl InteractionPolicy {
    pub(super) fn decide(&self, outcome: ActOutcome) -> ActDecision {
        if outcome.blocked {
            ActDecision::Blocked
        } else if outcome.soft_approval_requested && !outcome.waiting_for_tool_results {
            // The request itself ends the turn. Another model call can duplicate it.
            ActDecision::Complete
        } else if self.pauses(outcome) {
            ActDecision::Park
        } else if outcome.waiting_for_ask_user {
            // Unlike a URL result, an unanswered question needs an explicit reply.
            ActDecision::AnswerDefaults
        } else {
            ActDecision::Continue
        }
    }
    /// A mixed batch with a hard approval always parks, even without hints.
    pub fn pauses(&self, outcome: ActOutcome) -> bool {
        outcome.waiting_for_tool_results
            && if outcome.waiting_for_tool_approval {
                true
            } else if outcome.waiting_for_ask_user {
                self.ask_user_hint_enabled
            } else {
                self.setup_connection_hint_enabled
                    || (outcome.waiting_for_url_elicitation && self.url_elicitation_hint_enabled)
            }
    }
}
