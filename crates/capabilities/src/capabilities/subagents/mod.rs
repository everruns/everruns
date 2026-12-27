// Subagent Capability
//
// spawn_agent(target.type = "subagent") creates a child with parent_session_id set.
//
// Blueprint support: the subagent target accepts optional `blueprint` and `config`
// params. When blueprint is set, the child session uses the blueprint's
// TurnAgent (own prompt, tools, model) instead of inheriting parent's.
//
// Background mode (default): returns immediately with a task_id; a detached
// watcher (same pattern as spawn_background runs) sends the instructions,
// heartbeats the task registry, and settles the task on the child's terminal
// turn status. The task's OnTerminal wake policy notifies the parent session
// through the registry-level waker (knowledge/runtime-resources/session-tasks.md, Wake-ups).
// Foreground mode: blocks until subagent completes (send_message + wait_for_idle).
// When no session task registry is wired (embedders without background
// tracking), an unspecified mode degrades to foreground so results are not lost.
//
// Subagent naming: human-readable ("Test Runner"), unique per parent, case-insensitive.
// Spawn governance: child depth and root-tree task fan-out are bounded.

use super::delegation_result::{
    MESSAGE_SCHEMA_SPEC_KEY, RESULT_SCHEMA_SPEC_KEY, normalize_message_schema,
    normalize_result_schema, required_result_is_missing, result_value_for_task, truncate_summary,
};
#[cfg(test)]
use super::delegation_result::{ReportResultTool, ReportTaskProgressTool};
use super::subagent_helper_models::{choose_helper_model, fixed_blueprint_refuses_model};
use super::{
    Capability, CapabilityLocalization, CapabilityStatus, DelegationTargetProvider, RiskLevel,
    SPAWN_AGENT_CONCURRENCY_CLASS, SpawnMode,
};
use crate::background_run::{BackgroundRunPermit, try_acquire_background_run_permit};
use async_trait::async_trait;
use everruns_contracts::tool_types::ToolHints;
use everruns_contracts::typed_id::SessionId;
use everruns_core::helper_models::{HelperModelSettings, SpawnHelperModel};
use everruns_core::session::SessionSeedMode;
use everruns_core::session_task::{
    CreateSessionTask, SessionTask, SessionTaskFilter, SessionTaskState, SessionTaskUpdate,
    TASK_KIND_SESSION, TASK_KIND_SUBAGENT, TaskError, TaskExecutor, TaskExecutorPlugin, TaskLinks,
    TaskMessage, TaskWakePolicy, task_message_text,
};
use everruns_core::subagent_delegation::{PlatformCreateSessionRequest, SubagentSessionDelegate};
use everruns_core::tools::{Tool, ToolExecutionResult};
use everruns_core::{
    delegation_services::SpawnClaimResult, execution_loading::SessionStore,
    tool_context::ToolContext,
};

use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

pub const SUBAGENTS_CAPABILITY_ID: &str = "subagents";

/// Subagent capability — spawn and manage child agent sessions.
pub struct SubagentCapability;

impl Capability for SubagentCapability {
    fn id(&self) -> &str {
        SUBAGENTS_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "Subagents"
    }

    fn description(&self) -> &str {
        "Spawn and manage subagents for parallel task execution in isolated context windows."
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "Субагенти",
            "Запускайте субагентів і керуйте ними для паралельного виконання завдань в ізольованих контекстних вікнах.",
        )]
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("git-branch")
    }

    fn category(&self) -> Option<&str> {
        Some("Core")
    }

    fn risk_level(&self) -> RiskLevel {
        // Subagent recursion controls bound org cost/DoS exposure; keep
        // caller-supplied session capability overrides behind the admin gate.
        RiskLevel::High
    }

    fn features(&self) -> Vec<&'static str> {
        vec!["subagents"]
    }

    fn config_schema(&self) -> Option<Value> {
        let (helper_models_schema, helper_model_pick_schema) =
            everruns_core::helper_models::helper_model_config_schema();
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "max_subagent_depth": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 16,
                    "default": everruns_core::delegation_services::DEFAULT_MAX_SUBAGENT_DEPTH,
                    "description": "Maximum child depth allowed from a top-level session. Top-level sessions are depth 0; setting 0 blocks all subagent spawning."
                },
                "max_depth": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 16,
                    "description": "Alias for max_subagent_depth."
                },
                "max_active_descendant_tasks": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 1024,
                    "default": everruns_core::delegation_services::DEFAULT_MAX_ACTIVE_DESCENDANT_SUBAGENT_TASKS,
                    "description": "Maximum non-terminal descendant subagent tasks allowed under one root session. Counts queued, running, and awaiting_input tasks."
                },
                "max_concurrent_descendant_tasks": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 1024,
                    "description": "Alias for max_active_descendant_tasks."
                },
                "max_total_descendant_tasks": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 10000,
                    "default": everruns_core::delegation_services::DEFAULT_MAX_TOTAL_DESCENDANT_SUBAGENT_TASKS,
                    "description": "Maximum descendant subagent task records allowed under one root session before rejecting new spawns."
                },
                "max_active_detached_tasks": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 1024,
                    "default": everruns_core::delegation_services::DEFAULT_MAX_ACTIVE_DETACHED_TASKS,
                    "description": "Maximum non-terminal detached peer sessions allowed under one origin root session. Detached spawns reset depth but are still capped here so a loop cannot run unbounded (EVE-767)."
                },
                "max_total_detached_tasks": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 10000,
                    "default": everruns_core::delegation_services::DEFAULT_MAX_TOTAL_DETACHED_TASKS,
                    "description": "Maximum detached peer session task records allowed under one origin root session before rejecting new detached spawns."
                },
                "helper_models": helper_models_schema,
                "helper_model_pick": helper_model_pick_schema
            }
        }))
    }

    fn validate_config(&self, config: &Value) -> Result<(), String> {
        for key in ["max_subagent_depth", "max_depth"] {
            let Some(value) = config.get(key) else {
                continue;
            };
            let Some(depth) = value.as_u64() else {
                return Err(format!("{key} must be a non-negative integer"));
            };
            if depth > 16 {
                return Err(format!("{key} must be <= 16"));
            }
        }
        for key in [
            "max_active_descendant_tasks",
            "max_concurrent_descendant_tasks",
        ] {
            let Some(value) = config.get(key) else {
                continue;
            };
            let Some(max_active) = value.as_u64() else {
                return Err(format!("{key} must be a non-negative integer"));
            };
            if max_active > 1024 {
                return Err(format!("{key} must be <= 1024"));
            }
        }
        for key in ["max_total_descendant_tasks", "max_total_detached_tasks"] {
            let Some(value) = config.get(key) else {
                continue;
            };
            let Some(max_total) = value.as_u64() else {
                return Err(format!("{key} must be a non-negative integer"));
            };
            if max_total > 10_000 {
                return Err(format!("{key} must be <= 10000"));
            }
        }
        if let Some(value) = config.get("max_active_detached_tasks") {
            let Some(max_active) = value.as_u64() else {
                return Err("max_active_detached_tasks must be a non-negative integer".to_string());
            };
            if max_active > 1024 {
                return Err("max_active_detached_tasks must be <= 1024".to_string());
            }
        }
        everruns_core::helper_models::validate_helper_model_config(config)
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some(SUBAGENT_SYSTEM_PROMPT)
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![]
    }

    fn delegation_target_with_config(&self, config: &Value) -> Option<DelegationTargetProvider> {
        let helpers = HelperModelSettings::from_config(config);
        let tool = Box::new(SpawnSubagentAsAgentTool { helpers });
        Some(DelegationTargetProvider::new("subagent", tool).with_self(true))
    }
}

const SUBAGENT_SYSTEM_PROMPT: &str = "Spawn subagents for independent parallel work or separate context; avoid immediate sequential steps. Spawns are background by default: you get a task_id, keep working, and are notified on completion (monitor with get_task/wait_task). Use mode \"foreground\" only when blocked on the result. Nested subagents are allowed up to max_subagent_depth and root-tree task caps. Use blueprints for specialist tools/model.";
/// Task spec key holding spawn-time per-task push configs (EVE-682). The
/// webhook notifier reads this in addition to the DB-backed configs so
/// spawn-time and endpoint-created configs share one delivery path.
const PUSH_CONFIGS_SPEC_KEY: &str = "push_configs";
/// Valid `event_filter` members for a per-task push config.
const VALID_PUSH_EVENT_FILTERS: [&str; 3] = ["terminal", "awaiting_input", "message"];

pub use super::subagent_spawn_args::SpawnLifetime;
use super::subagent_spawn_args::{child_sandbox_mode, parse_fork_sandbox, parse_seed};

/// Per-slice wait used by the background watcher; the watcher loops slices
/// until the child reaches a terminal state or the overall cap is hit.
const BACKGROUND_WAIT_SLICE_SECS: u64 = 300;
/// Overall cap on a background subagent run. The child's own max-iterations
/// guard bounds each turn; this bounds pathological never-terminal children.
const BACKGROUND_MAX_WAIT_SECS: u64 = 6 * 60 * 60;
/// Watcher heartbeat cadence; the session task reaper treats heartbeats
/// stale after ~5 minutes, so this keeps live watchers well inside that.
const BACKGROUND_HEARTBEAT_INTERVAL_SECS: u64 = 15;
/// Backoff between wait slices for statuses that return immediately
/// (paused / waiting_for_tool_results) so the watcher does not spin.
const BACKGROUND_POLL_BACKOFF_SECS: u64 = 5;

fn terminal_subagent_status(wait_status: &str) -> Option<everruns_core::session::SubagentStatus> {
    match wait_status {
        // Plain `idle` only means the worker is ready for another turn — failed
        // turns also leave the session idle — so only explicit terminal
        // outcomes may settle the spawn handle and persist terminal metadata.
        "completed" => Some(everruns_core::session::SubagentStatus::Completed),
        "error" | "failed" => Some(everruns_core::session::SubagentStatus::Failed),
        "cancelled" => Some(everruns_core::session::SubagentStatus::Cancelled),
        "max_iterations_reached" => {
            Some(everruns_core::session::SubagentStatus::MaxIterationsReached)
        }
        // A sealed turn (no forward progress / budget exhausted) is terminal but
        // distinct from a failure — surface it so the parent can decide next steps.
        "sealed" => Some(everruns_core::session::SubagentStatus::Sealed),
        _ => None,
    }
}

fn terminal_subagent_task_state(
    subagent_status: &everruns_core::session::SubagentStatus,
) -> SessionTaskState {
    match subagent_status {
        everruns_core::session::SubagentStatus::Completed => SessionTaskState::Succeeded,
        everruns_core::session::SubagentStatus::Cancelled => SessionTaskState::Canceled,
        _ => SessionTaskState::Failed,
    }
}

/// Parse + validate the optional `push_configs` spawn arg (EVE-682).
///
/// # Security
///
/// Each config URL is SSRF-validated here at create time via
/// `validate_safe_url`, before it is embedded in the task spec. Delivery
/// (the webhook notifier) additionally pins DNS, closing the create→deliver
/// rebinding window. Returns the normalized array to embed under
/// `PUSH_CONFIGS_SPEC_KEY`, or `None` when absent/empty.
fn normalize_push_configs(arguments: &Value) -> Result<Option<Value>, ToolExecutionResult> {
    let Some(raw) = arguments
        .get(PUSH_CONFIGS_SPEC_KEY)
        .filter(|v| !v.is_null())
    else {
        return Ok(None);
    };
    let Some(entries) = raw.as_array() else {
        return Err(ToolExecutionResult::tool_error(
            "push_configs must be an array of { url, secret?, event_filter? } objects.",
        ));
    };
    if entries.is_empty() {
        return Ok(None);
    }
    let mut normalized = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            return Err(ToolExecutionResult::tool_error(
                "Each push_configs entry requires a string `url`.",
            ));
        };
        if let Err(e) = everruns_contracts::url_validation::validate_safe_url(url) {
            return Err(ToolExecutionResult::tool_error(format!(
                "Invalid push_configs url \"{url}\": {e}"
            )));
        }
        let mut obj = serde_json::Map::new();
        obj.insert("url".to_string(), Value::String(url.to_string()));
        if let Some(secret) = entry
            .get("secret")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            obj.insert("secret".to_string(), Value::String(secret.to_string()));
        }
        if let Some(filters) = entry.get("event_filter").filter(|v| !v.is_null()) {
            let Some(arr) = filters.as_array() else {
                return Err(ToolExecutionResult::tool_error(
                    "push_configs event_filter must be an array of strings.",
                ));
            };
            let mut out: Vec<Value> = Vec::new();
            for f in arr {
                let Some(f) = f.as_str() else {
                    return Err(ToolExecutionResult::tool_error(
                        "push_configs event_filter members must be strings.",
                    ));
                };
                if !VALID_PUSH_EVENT_FILTERS.contains(&f) {
                    return Err(ToolExecutionResult::tool_error(format!(
                        "Unknown push_configs event_filter \"{f}\". Valid: {}.",
                        VALID_PUSH_EVENT_FILTERS.join(", ")
                    )));
                }
                if !out.iter().any(|x| x.as_str() == Some(f)) {
                    out.push(Value::String(f.to_string()));
                }
            }
            if !out.is_empty() {
                obj.insert("event_filter".to_string(), Value::Array(out));
            }
        }
        normalized.push(Value::Object(obj));
    }
    Ok(Some(Value::Array(normalized)))
}

// =============================================================================
// Helper: get platform store from context
// =============================================================================

use super::util::{get_subagent_delegate, require_str_nonblank as require_str};

fn get_session_store(
    context: &ToolContext,
) -> Result<&dyn everruns_core::execution_loading::SessionStore, ToolExecutionResult> {
    context
        .session_store
        .as_ref()
        .map(|s| s.as_ref())
        .ok_or_else(|| {
            ToolExecutionResult::tool_error("Subagent tools require session_store context")
        })
}

async fn current_subagent_depth(
    session_store: &dyn SessionStore,
    session: &everruns_core::session::ExecutionSession,
    max_subagent_depth: u32,
) -> Result<u32, ToolExecutionResult> {
    if let Some(ancestors) = session_store
        .session_lineage(session.id)
        .await
        .map_err(ToolExecutionResult::internal_error)?
    {
        return Ok(u32::try_from(ancestors.len()).unwrap_or(u32::MAX));
    }
    let mut depth = 0_u32;
    let mut cursor = session.parent_session_id;

    while let Some(parent_id) = cursor {
        depth = depth.saturating_add(1);
        if depth > max_subagent_depth {
            return Ok(depth);
        }

        let parent = match session_store.get_session(parent_id).await {
            Ok(Some(parent)) => parent,
            Ok(None) => {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Cannot enforce max_subagent_depth: parent session {parent_id} was not found."
                )));
            }
            Err(error) => return Err(ToolExecutionResult::internal_error(error)),
        };
        cursor = parent.parent_session_id;
    }

    Ok(depth)
}

async fn root_session_for_subagent_tree(
    session_store: &dyn SessionStore,
    session: &everruns_core::session::ExecutionSession,
) -> Result<SessionId, ToolExecutionResult> {
    if let Some(ancestors) = session_store
        .session_lineage(session.id)
        .await
        .map_err(ToolExecutionResult::internal_error)?
    {
        return Ok(ancestors.last().copied().unwrap_or(session.id));
    }
    let mut root_id = session.id;
    let mut cursor = session.parent_session_id;
    let mut seen = HashSet::new();
    seen.insert(session.id);

    while let Some(parent_id) = cursor {
        if !seen.insert(parent_id) {
            return Err(ToolExecutionResult::tool_error(format!(
                "Cannot enforce subagent descendant task caps: session parent cycle detected at {parent_id}."
            )));
        }

        let parent = match session_store.get_session(parent_id).await {
            Ok(Some(parent)) => parent,
            Ok(None) => {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Cannot enforce subagent descendant task caps: parent session {parent_id} was not found."
                )));
            }
            Err(error) => return Err(ToolExecutionResult::internal_error(error)),
        };
        root_id = parent.id;
        cursor = parent.parent_session_id;
    }

    Ok(root_id)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DescendantTaskCounts {
    active: u32,
    total: u32,
}

async fn descendant_subagent_task_counts(
    registry: &dyn everruns_core::session_task::SessionTaskRegistry,
    root_session_id: SessionId,
    max_active: u32,
    max_total: u32,
) -> Result<DescendantTaskCounts, ToolExecutionResult> {
    let mut counts = DescendantTaskCounts::default();
    let mut queue = VecDeque::from([root_session_id]);
    let mut visited_sessions = HashSet::from([root_session_id]);

    while let Some(session_id) = queue.pop_front() {
        let tasks = registry
            .list(
                session_id,
                Some(&SessionTaskFilter {
                    kind: Some(TASK_KIND_SUBAGENT.to_string()),
                    state: None,
                }),
            )
            .await
            .map_err(ToolExecutionResult::internal_error)?;

        for task in tasks {
            counts.total = counts.total.saturating_add(1);
            if !task.state.is_terminal() {
                counts.active = counts.active.saturating_add(1);
            }

            if let Some(child_session_id) = task.links.child_session_id
                && visited_sessions.insert(child_session_id)
            {
                queue.push_back(child_session_id);
            }

            if counts.active >= max_active || counts.total >= max_total {
                return Ok(counts);
            }
        }
    }

    Ok(counts)
}

async fn enforce_subagent_task_caps(
    session_store: &dyn SessionStore,
    session: &everruns_core::session::ExecutionSession,
    context: &ToolContext,
) -> Result<(), ToolExecutionResult> {
    let Some(registry) = context.session_task_registry.as_ref() else {
        return Ok(());
    };
    let policy = context.subagent_nesting_policy;
    let max_active = policy.max_active_descendant_tasks();
    let max_total = policy.max_total_descendant_tasks();
    let root_session_id = root_session_for_subagent_tree(session_store, session).await?;
    let counts =
        descendant_subagent_task_counts(registry.as_ref(), root_session_id, max_active, max_total)
            .await?;

    if counts.active >= max_active {
        let attempted = counts.active.saturating_add(1);
        return Err(ToolExecutionResult::tool_error(format!(
            "Subagent active descendant task cap exceeded: spawning this subagent would create {attempted} non-terminal descendant tasks under root session {root_session_id}, but max_active_descendant_tasks is {max_active}."
        )));
    }

    if counts.total >= max_total {
        let attempted = counts.total.saturating_add(1);
        return Err(ToolExecutionResult::tool_error(format!(
            "Subagent total descendant task cap exceeded: spawning this subagent would create {attempted} descendant task records under root session {root_session_id}, but max_total_descendant_tasks is {max_total}."
        )));
    }

    Ok(())
}

/// Count detached peer tasks (`TASK_KIND_SESSION`) anywhere under the origin
/// subagent tree root (EVE-767). Unlike `descendant_subagent_task_counts`, the
/// BFS follows *every* task's `child_session_id` (subagent and detached alike)
/// so detached spawns made deep in the tree — by subagents or by other detached
/// peers — are all attributed to the origin root. Only `session`-kind tasks are
/// counted; subagent accounting is untouched.
async fn descendant_detached_task_counts(
    registry: &dyn everruns_core::session_task::SessionTaskRegistry,
    root_session_id: SessionId,
    max_active: u32,
    max_total: u32,
) -> Result<DescendantTaskCounts, ToolExecutionResult> {
    let mut counts = DescendantTaskCounts::default();
    let mut queue = VecDeque::from([root_session_id]);
    let mut visited_sessions = HashSet::from([root_session_id]);

    while let Some(session_id) = queue.pop_front() {
        // No kind filter: traversal must cross both subagent and detached
        // subtrees to find every detached spawn under the root.
        let tasks = registry
            .list(session_id, None)
            .await
            .map_err(ToolExecutionResult::internal_error)?;

        for task in tasks {
            if task.kind == TASK_KIND_SESSION {
                counts.total = counts.total.saturating_add(1);
                if !task.state.is_terminal() {
                    counts.active = counts.active.saturating_add(1);
                }
            }

            if let Some(child_session_id) = task.links.child_session_id
                && visited_sessions.insert(child_session_id)
            {
                queue.push_back(child_session_id);
            }

            if counts.active >= max_active || counts.total >= max_total {
                return Ok(counts);
            }
        }
    }

    Ok(counts)
}

/// Governance gate for a detached spawn (EVE-767). A detached peer resets depth
/// but is priced against the origin tree root: a loop of detached spawns is
/// bounded by the active/total detached caps, closing the uncapped-runaway side
/// door (TM-DOS). Non-detached subagent caps are enforced separately and are
/// unchanged.
async fn enforce_detached_spawn_caps(
    context: &ToolContext,
    root_session_id: SessionId,
) -> Result<(), ToolExecutionResult> {
    let Some(registry) = context.session_task_registry.as_ref() else {
        return Ok(());
    };
    let policy = context.subagent_nesting_policy;
    let max_active = policy.max_active_detached_tasks();
    let max_total = policy.max_total_detached_tasks();
    let counts =
        descendant_detached_task_counts(registry.as_ref(), root_session_id, max_active, max_total)
            .await?;

    if counts.active >= max_active {
        let attempted = counts.active.saturating_add(1);
        return Err(ToolExecutionResult::tool_error(format!(
            "Detached spawn active cap exceeded: spawning this detached session would create {attempted} non-terminal detached peer tasks under origin root session {root_session_id}, but max_active_detached_tasks is {max_active}."
        )));
    }

    if counts.total >= max_total {
        let attempted = counts.total.saturating_add(1);
        return Err(ToolExecutionResult::tool_error(format!(
            "Detached spawn total cap exceeded: spawning this detached session would create {attempted} detached peer task records under origin root session {root_session_id}, but max_total_detached_tasks is {max_total}."
        )));
    }

    Ok(())
}

async fn enforce_subagent_depth_cap(
    session_store: &dyn SessionStore,
    session: &everruns_core::session::ExecutionSession,
    context: &ToolContext,
) -> Result<(), ToolExecutionResult> {
    let max_subagent_depth = context.subagent_nesting_policy.max_subagent_depth();
    let current_depth = current_subagent_depth(session_store, session, max_subagent_depth).await?;
    let child_depth = current_depth.saturating_add(1);

    if child_depth > max_subagent_depth {
        return Err(ToolExecutionResult::tool_error(format!(
            "Subagent nesting depth cap exceeded: spawning this subagent would create depth {child_depth}, but max_subagent_depth is {max_subagent_depth}."
        )));
    }

    Ok(())
}

/// Mirror a terminal outcome onto the subagent's session task (best-effort;
/// tolerates a missing registry or task).
async fn finish_subagent_task(
    context: &ToolContext,
    task_id: Option<&str>,
    state: SessionTaskState,
    summary: Option<String>,
    error: Option<TaskError>,
) {
    let (Some(registry), Some(task_id)) = (context.session_task_registry.as_ref(), task_id) else {
        return;
    };
    let _ = registry
        .update(
            context.session_id,
            task_id,
            SessionTaskUpdate {
                state: Some(state),
                summary,
                error,
                ..Default::default()
            },
        )
        .await;
}

/// Find the session task tracking a subagent by its child session id.
async fn find_subagent_task(context: &ToolContext, child_id: SessionId) -> Option<SessionTask> {
    let registry = context.session_task_registry.as_ref()?;
    let tasks = registry
        .list(
            context.session_id,
            Some(&SessionTaskFilter {
                kind: Some(TASK_KIND_SUBAGENT.to_string()),
                state: None,
            }),
        )
        .await
        .ok()?;
    tasks
        .into_iter()
        .find(|task| task.links.child_session_id == Some(child_id))
}

mod executors;
mod spawn;

pub use executors::{DetachedSessionTaskExecutor, SubagentTaskExecutor};
pub use spawn::*;

#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;
