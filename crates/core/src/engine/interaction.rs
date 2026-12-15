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

impl ActDecision {
    pub(super) fn decide(
        outcome: ActOutcome,
        setup_connection: bool,
        url_elicitation: bool,
        ask_user: bool,
    ) -> Self {
        if outcome.blocked {
            Self::Blocked
        } else if outcome.soft_approval_requested && !outcome.waiting_for_tool_results {
            // The request itself ends the turn. Another model call can duplicate it.
            Self::Complete
        } else if act_pauses_turn(outcome, setup_connection, url_elicitation, ask_user) {
            Self::Park
        } else if outcome.waiting_for_ask_user {
            // Unlike a URL result, an unanswered question needs an explicit reply.
            Self::AnswerDefaults
        } else {
            Self::Continue
        }
    }
}

/// Whether an act outcome parks the turn, given the session's pause hints.
///
/// One definition, so every caller pauses on exactly the same conditions.
pub fn act_pauses_turn(
    outcome: ActOutcome,
    setup_connection_hint_enabled: bool,
    url_elicitation_hint_enabled: bool,
    ask_user_hint_enabled: bool,
) -> bool {
    outcome.waiting_for_tool_results
        && if outcome.waiting_for_tool_approval {
            true
        } else if outcome.waiting_for_ask_user {
            ask_user_hint_enabled
        } else {
            setup_connection_hint_enabled
                || (outcome.waiting_for_url_elicitation && url_elicitation_hint_enabled)
        }
}
