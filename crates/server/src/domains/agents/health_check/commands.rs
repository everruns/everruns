// Agent health check service + commands (knowledge/evaluation/agent-checks.md, tier-3).

use std::sync::Arc;

use everruns_contracts::typed_id::HealthCheckRunId;
use everruns_core::Caller;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use super::runner::{HealthCheckRunContext, HealthCheckTarget, spawn_health_check_run};
use super::types::{HealthCheckRun, LatestHealthCheckRun};
use crate::domains::common::*;
use crate::services::CapabilityService;
use crate::storage::CreateAgentHealthCheckRunRow;

/// How many runs `list` returns.
const LIST_LIMIT: i64 = 20;

/// Service that triggers and reads agent health check runs. Constructed in
/// `app_builder` and attached to `Ctx`. Mirrors `EvalService`.
pub struct AgentHealthCheckService {
    run_ctx: Arc<HealthCheckRunContext>,
    capability_service: Arc<CapabilityService>,
}

impl AgentHealthCheckService {
    pub fn new(
        run_ctx: Arc<HealthCheckRunContext>,
        capability_service: Arc<CapabilityService>,
    ) -> Self {
        Self {
            run_ctx,
            capability_service,
        }
    }

    /// Resolve the agent's config, create a run row, and spawn the background
    /// execution. Returns the pending run immediately.
    pub async fn trigger(
        &self,
        caller: &Caller,
        agent_id: &str,
    ) -> Result<HealthCheckRun, CommandError> {
        let org_id = caller.org_id;
        let agent = crate::domains::agents::queries::resolve(&self.run_ctx.db, org_id, agent_id)
            .await?
            .ok_or_else(|| CommandError::not_found("Agent"))?;

        let (resolved_prompt, tools) = self
            .capability_service
            .preview(org_id, &agent.system_prompt, &agent.capabilities)
            .await?;
        let tool_listing = tools
            .iter()
            .map(|t| format!("- {}: {}", t.name(), t.description()))
            .collect::<Vec<_>>()
            .join("\n");

        let model_id = agent.default_model_id.map(|m| m.to_string());
        let config_hash = config_hash(&resolved_prompt, &tool_listing, model_id.as_deref());

        // Refuse an oversized config before charging admission, so a request
        // that can never run does not spend anyone's budget.
        super::generate::generation_input(
            agent.description.as_deref(),
            &resolved_prompt,
            &tool_listing,
        )
        .map_err(CommandError::bad_request)?;
        // THREAT[TM-DOS-055]: admission lives here, not in one transport, so
        // REST, `POST /v1/platform/commands/...`, MCP execute and the Platform shell
        // all share one per-org / per-caller window and a global concurrency
        // slot, held by the background run until it ends.
        let permit = crate::domains::agents::analysis::acquire_health_check_permit(caller)
            .map_err(|e| {
                let retry_after_seconds = match e {
                    crate::domains::agents::analysis::AnalysisAdmissionError::RateLimited {
                        retry_after_seconds,
                    }
                    | crate::domains::agents::analysis::AnalysisAdmissionError::Busy {
                        retry_after_seconds,
                    } => retry_after_seconds,
                };
                CommandError::rate_limited(
                    "Agent health check rate limit exceeded; please try again later",
                )
                .with_code(&everruns_contracts::error_codes::AGENT_HEALTH_CHECK_RATE_LIMITED)
                .with_retry_after(retry_after_seconds)
            })?;

        let public_id = format!("healthcheck_{:032x}", Uuid::now_v7().as_u128());
        let row = self
            .run_ctx
            .db
            .create_agent_health_check_run(
                org_id,
                CreateAgentHealthCheckRunRow {
                    public_id,
                    agent_id: Some(agent.internal_id),
                    config_hash,
                    model_id: model_id.clone(),
                },
            )
            .await?;

        spawn_health_check_run(
            self.run_ctx.clone(),
            HealthCheckTarget {
                org_id,
                run_id: row.id,
                agent_internal_id: agent.internal_id,
                agent_public_id: agent.public_id,
                model_id,
                description: agent.description.clone(),
                resolved_system_prompt: resolved_prompt,
                tool_listing,
            },
            permit,
        );

        Ok(HealthCheckRun::from(row))
    }

    pub async fn get(
        &self,
        caller: &Caller,
        agent_id: &str,
        run_id: &str,
    ) -> Result<HealthCheckRun, CommandError> {
        let run_id: HealthCheckRunId = run_id
            .parse()
            .map_err(|_| CommandError::bad_request("Invalid health check run id"))?;
        let agent =
            crate::domains::agents::queries::resolve(&self.run_ctx.db, caller.org_id, agent_id)
                .await?
                .ok_or_else(|| CommandError::not_found("Agent"))?;
        let row = self
            .run_ctx
            .db
            .get_agent_health_check_run(caller.org_id, &run_id.to_string())
            .await?
            // Scope the run to the agent in the path: a run for a different
            // agent is treated as not found rather than returned on a
            // mismatched URL.
            .filter(|row| row.agent_id == Some(agent.internal_id))
            .ok_or_else(|| CommandError::not_found("Health check run"))?;
        Ok(HealthCheckRun::from_row_at(row, chrono::Utc::now()))
    }

    pub async fn list(
        &self,
        caller: &Caller,
        agent_id: &str,
    ) -> Result<Vec<HealthCheckRun>, CommandError> {
        let agent =
            crate::domains::agents::queries::resolve(&self.run_ctx.db, caller.org_id, agent_id)
                .await?
                .ok_or_else(|| CommandError::not_found("Agent"))?;
        let rows = self
            .run_ctx
            .db
            .list_agent_health_check_runs(caller.org_id, agent.internal_id, LIST_LIMIT)
            .await?;
        let now = chrono::Utc::now();
        Ok(rows
            .into_iter()
            .map(|row| HealthCheckRun::from_row_at(row, now))
            .collect())
    }

    /// Latest run for the agent (any config), paired with whether the agent's
    /// current resolved config differs from that run's. Lets the editor show
    /// prior results on mount and hint when they're stale. Read-only: it never
    /// triggers a new LLM run.
    pub async fn latest(
        &self,
        caller: &Caller,
        agent_id: &str,
    ) -> Result<LatestHealthCheckRun, CommandError> {
        let org_id = caller.org_id;
        let agent = crate::domains::agents::queries::resolve(&self.run_ctx.db, org_id, agent_id)
            .await?
            .ok_or_else(|| CommandError::not_found("Agent"))?;

        let rows = self
            .run_ctx
            .db
            .list_agent_health_check_runs(org_id, agent.internal_id, 1)
            .await?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(LatestHealthCheckRun {
                run: None,
                config_changed: false,
            });
        };

        // Recompute the current resolved-config hash the same way `trigger`
        // does; a mismatch means this run predates the agent's current config.
        let (resolved_prompt, tools) = self
            .capability_service
            .preview(org_id, &agent.system_prompt, &agent.capabilities)
            .await?;
        let tool_listing = tools
            .iter()
            .map(|t| format!("- {}: {}", t.name(), t.description()))
            .collect::<Vec<_>>()
            .join("\n");
        let model_id = agent.default_model_id.map(|m| m.to_string());
        let current_hash = config_hash(&resolved_prompt, &tool_listing, model_id.as_deref());

        let config_changed = row.config_hash != current_hash;
        Ok(LatestHealthCheckRun {
            // Apply the same staleness guard as get/list so a crashed in-flight
            // latest run surfaces as failed rather than a perpetual spinner.
            run: Some(HealthCheckRun::from_row_at(row, chrono::Utc::now())),
            config_changed,
        })
    }
}

/// Stable hash of the resolved config a run targets.
fn config_hash(resolved_prompt: &str, tool_listing: &str, model_id: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(resolved_prompt.as_bytes());
    hasher.update([0u8]);
    hasher.update(tool_listing.as_bytes());
    hasher.update([0u8]);
    hasher.update(model_id.unwrap_or("").as_bytes());
    hex::encode(hasher.finalize())
}

fn service(ctx: &Ctx) -> Result<Arc<AgentHealthCheckService>, CommandError> {
    ctx.health_check_service.clone().ok_or_else(|| {
        // The service is wired only when the deployment has both the system
        // utility LLM (generates/judges cases) and a default harness (hosts
        // the sessions), so keep the message general rather than naming one.
        CommandError::bad_request("Agent health checks are not available on this deployment")
    })
}

// ============================================================================
// Commands
// ============================================================================

/// Trigger a behavioral health check for an agent.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct TriggerAgentHealthCheck {
    /// Agent's prefixed public identifier, or its name.
    pub agent_id: String,
}

#[command(
    name = "trigger_agent_health_check",
    category = "agents",
    description = "Run a behavioral health check (generated smoke tests) against an agent.",
    method = "POST",
    path = "/v1/platform/agents/{agent_id}/health-checks",
    policy = crate::domains::agents::AGENT_HEALTH_CHECK_RUN,
    read_only = false,
    cli = CliRoute::new(&["agents", "health-checks"], "trigger").with_examples(&[CliExample::new("Smoke-test an agent's behavior after changing its prompt", "everruns agents health-checks trigger --agent-id agent_01h9 --reason 'Verify the prompt rewrite'",)]),
)]
impl Command for TriggerAgentHealthCheck {
    type Output = HealthCheckRun;

    async fn execute(self, ctx: &Ctx) -> Result<HealthCheckRun, CommandError> {
        service(ctx)?.trigger(&ctx.caller, &self.agent_id).await
    }
}

/// Get a health check run by id.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetAgentHealthCheckRun {
    /// Agent's prefixed public identifier, or its name.
    pub agent_id: String,
    /// Health check run's prefixed public identifier.
    pub run_id: String,
}

#[command(
    name = "get_agent_health_check_run",
    category = "agents",
    description = "Get a single agent health check run with its results.",
    method = "GET",
    path = "/v1/platform/agents/{agent_id}/health-checks/{run_id}",
    policy = crate::domains::agents::AGENT_VIEW,
    cli = CliRoute::new(&["agents", "health-checks"], "get").with_examples(&[CliExample::new("Read the results of one health check run", "everruns agents health-checks get --agent-id agent_01h9 --run-id healthcheck_01h9",)]),
)]
impl Command for GetAgentHealthCheckRun {
    type Output = HealthCheckRun;

    async fn execute(self, ctx: &Ctx) -> Result<HealthCheckRun, CommandError> {
        service(ctx)?
            .get(&ctx.caller, &self.agent_id, &self.run_id)
            .await
    }
}

/// List recent health check runs for an agent.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListAgentHealthCheckRuns {
    /// Agent's prefixed public identifier, or its name.
    pub agent_id: String,
}

#[command(
    name = "list_agent_health_check_runs",
    category = "agents",
    description = "List recent health check runs for an agent.",
    method = "GET",
    path = "/v1/platform/agents/{agent_id}/health-checks",
    policy = crate::domains::agents::AGENT_VIEW,
    cli = CliRoute::new(&["agents", "health-checks"], "list").with_examples(&[CliExample::new("Review recent health check runs and their outcomes", "everruns agents health-checks list --agent-id agent_01h9",)]),
)]
impl Command for ListAgentHealthCheckRuns {
    type Output = Vec<HealthCheckRun>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<HealthCheckRun>, CommandError> {
        service(ctx)?.list(&ctx.caller, &self.agent_id).await
    }
}

/// Get the latest health check run for an agent, without triggering a new one.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetLatestAgentHealthCheckRun {
    /// Agent's prefixed public identifier, or its name.
    pub agent_id: String,
}

#[command(
    name = "get_latest_agent_health_check_run",
    category = "agents",
    description = "Get the latest health check run for an agent, with a stale-config flag.",
    method = "GET",
    path = "/v1/platform/agents/{agent_id}/health-checks/latest",
    policy = crate::domains::agents::AGENT_VIEW,
    cli = CliRoute::new(&["agents", "health-checks", "latest"], "get").with_examples(&[CliExample::new("See the newest run and whether the agent changed since it", "everruns agents health-checks latest get --agent-id agent_01h9",)]),
)]
impl Command for GetLatestAgentHealthCheckRun {
    type Output = LatestHealthCheckRun;

    async fn execute(self, ctx: &Ctx) -> Result<LatestHealthCheckRun, CommandError> {
        service(ctx)?.latest(&ctx.caller, &self.agent_id).await
    }
}
