// Session trace API: the bounded reads behind the session Trace view.
//
// Business logic lives in `crate::domains::session_trace`; this file only
// mounts its commands on the generic command handler.
// See knowledge/ui/session-trace.md.

use crate::api::command_http::CommandRouterExt;
use crate::api::state::ApiState;
use crate::domains::session_cost::{GetSessionCost, GetSessionRun};
use crate::domains::session_trace::{
    GetSessionGenerationRequest, GetSessionTrace, GetSessionTraceStep, GetSessionTraceTurnInput,
    ListSessionTraceRequest, ListSessionTraceSteps, ListSessionTraceTurnEvents,
    ListSessionTraceTurns,
};
use axum::Router;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .command::<GetSessionTrace>()
        .command::<ListSessionTraceTurns>()
        .command::<GetSessionTraceTurnInput>()
        .command::<ListSessionTraceSteps>()
        .command::<GetSessionTraceStep>()
        .command::<ListSessionTraceRequest>()
        .command::<GetSessionGenerationRequest>()
        .command::<ListSessionTraceTurnEvents>()
        // The Cost tab's read shares the trace index, so it mounts here.
        .command::<GetSessionCost>()
        // The whole run: every agent session under the first one.
        .command::<GetSessionRun>()
        .with_state(state)
}
