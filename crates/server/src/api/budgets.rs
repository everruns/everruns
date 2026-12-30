// Budget HTTP routes. Every command is served by the generic `#[command(http = ..)]`
// handler; only the policy config endpoint is hand-written.
// Routes use ResolvedOrg: org derived from auth context (API key or cookie)

use crate::api::state::ApiState;
use crate::auth::ResolvedOrg;
use crate::domains::budgets::cost_commands::{
    CreateCostRate, GetAgentCost, GetCostSettings, GetCostSummary, ListCostRates, RetireCostRate,
    UpdateCostSettings,
};
pub use crate::domains::budgets::types::{CreateBudgetRequest, TopUpRequest, UpdateBudgetRequest};
use crate::domains::budgets::{
    BUDGET_MANAGE, BUDGET_VIEW, CheckBudget, CheckSessionBudgets, CreateBudget, DeleteBudget,
    GetBudget, ListBudgetLedger, ListBudgets, ListSessionBudgets, ResumeSessionBudgets,
    TopUpBudget, UpdateBudgetCmd,
};
use axum::{Json, Router, extract::State, routing::get};
use everruns_core::{Caller, ResourceConfigResponse, evaluate_policies_with};

use super::command_http::CommandRouterExt;

// ============================================================================
// Routes
// ============================================================================

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .command::<CreateBudget>()
        .command::<ListBudgets>()
        .route("/v1/platform/budgets/config", get(budget_config))
        .command::<GetBudget>()
        .command::<UpdateBudgetCmd>()
        .command::<DeleteBudget>()
        .command::<TopUpBudget>()
        .command::<ListBudgetLedger>()
        .command::<CheckBudget>()
        .command::<ListSessionBudgets>()
        .command::<CheckSessionBudgets>()
        .command::<ResumeSessionBudgets>()
        .command::<ListCostRates>()
        .command::<CreateCostRate>()
        .command::<RetireCostRate>()
        .command::<GetCostSummary>()
        .command::<GetAgentCost>()
        .command::<GetCostSettings>()
        .command::<UpdateCostSettings>()
        .with_state(state)
}

async fn budget_config(
    org: ResolvedOrg,
    State(state): State<ApiState>,
) -> Json<ResourceConfigResponse> {
    let caller = Caller::from(&org);
    let policies = evaluate_policies_with(
        state.auth.permission_resolver.as_ref(),
        &caller,
        &[&BUDGET_VIEW, &BUDGET_MANAGE],
    );
    Json(ResourceConfigResponse { policies })
}
