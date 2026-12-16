//! Stateful execution over the shared turn planner.
//!
//! [`TurnExecution`] is the abstract execution kernel. Hosts decide how an
//! execution is driven and stored, while this type owns the current
//! [`TurnState`] and the rules for advancing it after every phase.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::engine::{
    ActOutcome, InteractionPolicy, TurnLifecycleEffect, TurnPlan, TurnState, plan_after_act,
};

/// One engine decision and the ordered lifecycle effects it requires.
#[derive(Debug, Clone)]
pub struct ExecutionTransition {
    /// The next semantic step for the execution driver.
    pub plan: TurnPlan,
    /// Effects the driver must apply in order before scheduling the plan.
    pub effects: Vec<TurnLifecycleEffect>,
}

/// Serializable checkpoint for both live and restored turns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnExecution {
    state: TurnState,
}

impl TurnExecution {
    /// Start or restore an execution from its engine state.
    pub fn new(state: TurnState) -> Self {
        Self { state }
    }

    /// Consume the execution and return its checkpoint value.
    pub fn into_state(self) -> TurnState {
        self.state
    }

    pub(crate) fn advance_reason(
        &mut self,
        result: super::ReasonResult,
        decision: super::turn::ReasonDecision,
        pending: usize,
        now: DateTime<Utc>,
    ) -> ExecutionTransition {
        let (plan, effects) =
            super::turn::advance_reason(&mut self.state, result, decision, pending, now);
        ExecutionTransition { plan, effects }
    }
    pub fn state(&self) -> &TurnState {
        &self.state
    }

    pub fn after_reason(
        &mut self,
        result: super::ReasonResult,
        pending: usize,
        now: DateTime<Utc>,
    ) -> ExecutionTransition {
        let decision = super::turn::ReasonDecision::decide(&self.state, &result, now);
        self.advance_reason(result, decision, pending, now)
    }

    pub fn after_act(
        &mut self,
        outcome: ActOutcome,
        now: DateTime<Utc>,
        policy: InteractionPolicy,
    ) -> ExecutionTransition {
        let (plan, effects) = plan_after_act(&self.state, now, outcome, policy);
        if let TurnPlan::ScheduleReason(next) | TurnPlan::WaitForToolResults { resume: next } =
            &plan
        {
            self.state = next.clone();
        }
        ExecutionTransition { plan, effects }
    }
}

#[cfg(test)]
mod tests {
    use everruns_contracts::typed_id::{HarnessId, MessageId, SessionId};

    use super::*;

    fn state() -> TurnState {
        TurnState {
            org_id: 1,
            session_id: SessionId::new(),
            harness_id: HarnessId::new(),
            agent_id: None,
            input_message_id: MessageId::new(),
            turn_id: None,
            previous_response_id: None,
            iteration: 1,
            request_id: None,
            started_at: None,
            projection: Default::default(),
            time_to_first_token_ms: None,
            final_message_id: None,
            final_answer_preview: None,
        }
    }

    #[test]
    fn review_crossing_the_deadline_cannot_schedule_another_request() {
        use crate::engine::{MAX_TURN_DURATION, ReasonResult, turn::ReasonDecision};
        use everruns_contracts::turn::TurnStopReason;
        let now = Utc::now();
        let mut execution = TurnExecution::new(TurnState {
            started_at: Some(now),
            ..state()
        });
        let reason = ReasonResult {
            success: true,
            max_iterations: 5,
            ..ReasonResult::default()
        };
        let decision = ReasonDecision::decide(execution.state(), &reason, now);
        assert_eq!(decision, ReasonDecision::CheckCompletion);
        let transition = execution.advance_reason(reason, decision, 1, now + MAX_TURN_DURATION);
        assert!(matches!(
            transition.plan,
            TurnPlan::Complete {
                stop_reason: TurnStopReason::MaxTurnRequests,
                ..
            }
        ));
    }

    #[test]
    fn execution_checkpoint_round_trips() {
        let execution = TurnExecution::new(state());
        let bytes = serde_json::to_vec(&execution).expect("serialize execution");
        let restored: TurnExecution =
            serde_json::from_slice(&bytes).expect("restore execution checkpoint");

        assert_eq!(restored.state().session_id, execution.state().session_id);
        assert_eq!(
            restored.state().input_message_id,
            execution.state().input_message_id
        );
    }
}
