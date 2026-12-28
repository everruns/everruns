//! Session Schedule Capability
//!
//! Provides tools for scheduling future work within a session:
//! - `create_schedule`: Schedule a task (one-shot or recurring cron)
//! - `cancel_schedule`: Cancel/disable a schedule
//! - `list_schedules`: List the current session's live schedules

use super::{Capability, CapabilityLocalization, CapabilityStatus};
use async_trait::async_trait;
use everruns_contracts::runtime::session_schedule::stop_reason;
use everruns_contracts::tool_types::ToolHints;
use everruns_core::session_schedule::SessionSchedule;
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::{Tool, ToolExecutionResult};
use serde_json::{Value, json};

pub const SESSION_SCHEDULE_CAPABILITY_ID: &str = "session_schedule";

/// The limits are stated in the description itself, so the model knows them
/// before it calls (2026-11-01 decision: limits must be visible to the agent in
/// the description, the argument schema, validation errors and the result).
static CREATE_SCHEDULE_DESCRIPTION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "Schedule a future task in this session. Provide description and either scheduled_at (one-shot) or cron_expression (recurring). {} To wait for something without waking for nothing, pass script, wake_when or wake_if: a fire whose check does not pass costs you no turn. Cancel the schedule as soon as stop_when is met.",
        everruns_core::session_schedule::schedule_limits_summary()
    )
});

/// Session schedule capability — lets the agent schedule future work.
pub struct SessionScheduleCapability;

impl Capability for SessionScheduleCapability {
    fn id(&self) -> &str {
        SESSION_SCHEDULE_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "Schedules"
    }

    fn description(&self) -> &str {
        "Schedule future tasks within the current session. Supports one-shot and recurring (cron) schedules."
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "Розклади",
            "Плануйте майбутні завдання в межах поточної сесії. Підтримує одноразові та повторювані (cron) розклади.",
        )]
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("clock")
    }

    fn category(&self) -> Option<&str> {
        Some("Core")
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some(
            "When a schedule fires, you will receive a message with the task description and should execute it. A scheduled run sees that task, the latest conversation summary and the last messages of the schedule's earlier runs, not the rest of the session, so write the description as a complete, self-contained instruction. Maximum 5 active schedules per session. A recurring schedule has an end (ends_at or max_runs) and a stop_when condition; cancel it with cancel_schedule as soon as the condition is met, and do not keep polling for something that can no longer happen.",
        )
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(CreateScheduleTool),
            Box::new(CancelScheduleTool),
            Box::new(ListSchedulesTool),
        ]
    }

    fn features(&self) -> Vec<&'static str> {
        vec!["schedules"]
    }
}

// ============================================================================
// create_schedule tool
// ============================================================================

pub struct CreateScheduleTool;

#[async_trait]
impl Tool for CreateScheduleTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        everruns_core::tool_narration::narrate_session_schedule(
            self.name(),
            &tool_call.arguments,
            phase,
            locale,
        )
    }

    fn name(&self) -> &str {
        "create_schedule"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Create Schedule")
    }

    fn description(&self) -> &str {
        CREATE_SCHEDULE_DESCRIPTION.as_str()
    }

    fn parameters_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "description": {
                    "type": "string",
                    "description": "What the agent should do when the schedule fires. Make it self-contained: a scheduled run sees this text and the schedule's recent runs, not the rest of the conversation."
                },
                "cron_expression": {
                    "type": "string",
                    "description": "Standard 5-field cron expression for recurring schedules: minute hour day-of-month month day-of-week, with day-of-week 0-6 from Sunday (7 is also Sunday), read in `timezone` (e.g., '0 3 * * *' daily at 03:00, '0 18 * * 0' Sundays at 18:00)"
                },
                "scheduled_at": {
                    "type": "string",
                    "description": "ISO 8601 datetime for one-shot schedule (e.g., '2026-02-19T03:00:00Z')"
                },
                "timezone": {
                    "type": "string",
                    "description": "IANA timezone (e.g., 'America/New_York'). Default: UTC"
                }
            },
            "required": ["description"],
            "additionalProperties": false
        });
        if let Some(properties) = schema["properties"].as_object_mut() {
            properties
                .extend(everruns_core::session_schedule::ScheduleBounds::tool_schema_properties());
            properties
                .extend(everruns_core::session_schedule::ScheduleBounds::check_schema_properties());
        }
        schema
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "create_schedule requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let description = match arguments.get("description").and_then(|v| v.as_str()) {
            Some(d) if !d.trim().is_empty() => d.trim().to_string(),
            _ => return ToolExecutionResult::tool_error("Missing required parameter: description"),
        };

        let cron_expression = arguments
            .get("cron_expression")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let scheduled_at = arguments
            .get("scheduled_at")
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&chrono::Utc));

        if cron_expression.is_none() && scheduled_at.is_none() {
            return ToolExecutionResult::tool_error(
                "Must provide either cron_expression (recurring) or scheduled_at (one-shot)",
            );
        }

        let timezone = arguments
            .get("timezone")
            .and_then(|v| v.as_str())
            .unwrap_or("UTC")
            .to_string();

        let bounds = match arguments
            .as_object()
            .map(|args| {
                everruns_core::session_schedule::ScheduleBounds::from_tool_args(args)?
                    .with_check_from_tool_args(args)
            })
            .transpose()
        {
            Ok(bounds) => bounds.unwrap_or_default(),
            Err(message) => return ToolExecutionResult::tool_error(message),
        };
        if let Some(problem) = missing_script(context, bounds.check.as_ref()).await {
            return ToolExecutionResult::tool_error(problem);
        }

        let Some(store) = &context.schedule_store else {
            return ToolExecutionResult::tool_error("Schedule store not available in this context");
        };

        match store
            .create_schedule_enforcing_limits(
                context.session_id,
                description,
                cron_expression,
                scheduled_at,
                timezone,
                bounds,
            )
            .await
        {
            // Echo what was granted, so the transcript shows the end, the run
            // count and the budget the schedule actually has.
            Ok(schedule) => ToolExecutionResult::success(json!({
                "schedule_id": schedule.id.to_string(),
                "description": schedule.description,
                "schedule_type": schedule.schedule_type,
                "cron_expression": schedule.cron_expression,
                "scheduled_at": schedule.scheduled_at,
                "timezone": schedule.timezone,
                "next_trigger_at": schedule.next_trigger_at,
                "enabled": schedule.enabled,
                "ends_at": schedule.ends_at,
                "max_runs": schedule.max_runs,
                "stop_when": schedule.stop_when,
                "budget": schedule.budget,
                "check": schedule.check,
                "created": true,
            })),
            Err(everruns_core::session_schedule::ScheduleLimitError::Store(e)) => {
                ToolExecutionResult::internal_error(e)
            }
            Err(everruns_core::session_schedule::ScheduleLimitError::Rejected(msg)) => {
                ToolExecutionResult::tool_error(msg)
            }
        }
    }
}

/// Why the check's script cannot run, when this agent's scripts can be read: a
/// misspelled name would otherwise only show as wake-ups that never check.
async fn missing_script(
    context: &ToolContext,
    check: Option<&everruns_contracts::runtime::wake_check::WakeCheck>,
) -> Option<String> {
    let name = &check?.script.as_ref()?.script;
    let scripts = context
        .extensions
        .get::<everruns_contracts::runtime::saved_scripts::SavedScripts>()?;
    let saved = scripts.store.list().await.ok()?;
    (!saved.iter().any(|script| &script.name == name))
        .then(|| format!("There is no saved script named '{name}'. Save it first."))
}

// ============================================================================
// cancel_schedule tool
// ============================================================================

pub struct CancelScheduleTool;

#[async_trait]
impl Tool for CancelScheduleTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        everruns_core::tool_narration::narrate_session_schedule(
            self.name(),
            &tool_call.arguments,
            phase,
            locale,
        )
    }

    fn name(&self) -> &str {
        "cancel_schedule"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Cancel Schedule")
    }

    fn description(&self) -> &str {
        "Cancel (disable) an active schedule by its ID."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "schedule_id": {
                    "type": "string",
                    "description": "The schedule ID to cancel (e.g., 'sched_...')"
                }
            },
            "required": ["schedule_id"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default().with_destructive(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "cancel_schedule requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let schedule_id_str = match arguments.get("schedule_id").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() => s.trim(),
            _ => return ToolExecutionResult::tool_error("Missing required parameter: schedule_id"),
        };

        let schedule_id = match schedule_id_str.parse::<everruns_contracts::typed_id::ScheduleId>()
        {
            Ok(id) => id,
            Err(_) => {
                return ToolExecutionResult::tool_error(format!(
                    "Invalid schedule_id format: {schedule_id_str}"
                ));
            }
        };

        let Some(store) = &context.schedule_store else {
            return ToolExecutionResult::tool_error("Schedule store not available in this context");
        };

        match store.cancel_schedule(context.session_id, schedule_id).await {
            Ok(schedule) => ToolExecutionResult::success(json!({
                "schedule_id": schedule.id.to_string(),
                "description": schedule.description,
                "enabled": schedule.enabled,
                "cancelled": true,
            })),
            Err(e) => ToolExecutionResult::internal_error(e),
        }
    }
}

// ============================================================================
// list_schedules tool
// ============================================================================

/// Finished or cancelled schedules `include_finished` lists, newest first.
const FINISHED_SCHEDULES_LISTED: usize = 20;

pub struct ListSchedulesTool;

#[async_trait]
impl Tool for ListSchedulesTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        everruns_core::tool_narration::narrate_session_schedule(
            self.name(),
            &tool_call.arguments,
            phase,
            locale,
        )
    }

    fn name(&self) -> &str {
        "list_schedules"
    }

    fn display_name(&self) -> Option<&str> {
        Some("List Schedules")
    }

    fn description(&self) -> &str {
        "List this session's live schedules, including ones the system stopped (budget ran out, runaway) that may need attention. Pass include_finished to also see the most recent finished or cancelled ones."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "include_finished": {
                    "type": "boolean",
                    "description": "Also list finished or cancelled schedules, newest first, up to 20."
                }
            },
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "list_schedules requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let Some(store) = &context.schedule_store else {
            return ToolExecutionResult::tool_error("Schedule store not available in this context");
        };
        let include_finished = arguments
            .get("include_finished")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        match store.list_schedules(context.session_id).await {
            Ok(schedules) => {
                // Decision (2026-12-25): a long-lived session keeps every
                // schedule it ever made. Listing them all put ~17k tokens of
                // November's finished one-shots into each call of the
                // Housekeeping agent, so finished ones are opt-in and capped.
                // A schedule the system stopped (budget ran out, runaway,
                // quota recheck) is not finished: it stays listed so the
                // agent can see it and say so.
                let (live, mut finished): (Vec<_>, Vec<_>) = schedules
                    .iter()
                    .partition(|s| s.enabled || stopped_by_system(s));
                let finished_total = finished.len();
                finished.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
                finished.truncate(if include_finished {
                    FINISHED_SCHEDULES_LISTED
                } else {
                    0
                });
                let items: Vec<Value> = live
                    .iter()
                    .chain(finished.iter())
                    .map(|s| {
                        json!({
                            "schedule_id": s.id.to_string(),
                            "description": s.description,
                            "schedule_type": s.schedule_type,
                            "cron_expression": s.cron_expression,
                            "scheduled_at": s.scheduled_at,
                            "timezone": s.timezone,
                            "enabled": s.enabled,
                            "next_trigger_at": s.next_trigger_at,
                            "last_triggered_at": s.last_triggered_at,
                            "trigger_count": s.trigger_count,
                            "ends_at": s.ends_at,
                            "max_runs": s.max_runs,
                            "stop_when": s.stop_when,
                            "stop_reason": s.stop_reason,
                            "budget": s.budget,
                            "check": s.check,
                        })
                    })
                    .collect();

                ToolExecutionResult::success(json!({
                    "schedules": items,
                    "total": live.len(),
                    "finished_total": finished_total,
                }))
            }
            Err(e) => ToolExecutionResult::internal_error(e),
        }
    }
}

/// Stopped by the system rather than run to its end or cancelled, so it may
/// need the agent's or a person's attention.
fn stopped_by_system(schedule: &SessionSchedule) -> bool {
    schedule.deleted_at.is_none()
        && matches!(
            schedule.stop_reason.as_deref(),
            Some(
                stop_reason::BUDGET_EXHAUSTED
                    | stop_reason::RUNAWAY
                    | "quota_reauthorization_required"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;
    use everruns_contracts::typed_id::{ScheduleId, SessionId};
    use everruns_core::session_services::SessionScheduleStore;
    use std::sync::{Arc, Mutex};

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<String>,
    }

    impl EnvVarGuard {
        fn unset(key: &'static str) -> Self {
            let previous = std::env::var(key).ok();
            unsafe { std::env::remove_var(key) };
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => unsafe { std::env::set_var(self.key, value) },
                None => unsafe { std::env::remove_var(self.key) },
            }
        }
    }

    #[derive(Clone)]
    struct MockScheduleStore {
        schedules: Arc<Mutex<Vec<SessionSchedule>>>,
    }

    impl MockScheduleStore {
        fn new() -> Self {
            Self {
                schedules: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[async_trait]
    impl SessionScheduleStore for MockScheduleStore {
        async fn create_schedule(
            &self,
            session_id: SessionId,
            description: String,
            cron_expression: Option<String>,
            scheduled_at: Option<chrono::DateTime<Utc>>,
            timezone: String,
        ) -> everruns_contracts::error::Result<SessionSchedule> {
            let schedule = SessionSchedule {
                id: ScheduleId::new(),
                session_id,
                owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
                resolved_owner_user_id: None,
                owner: None,
                effective_owner: None,
                description,
                schedule_type: SessionSchedule::derive_type(&cron_expression),
                cron_expression,
                scheduled_at,
                timezone,
                enabled: true,
                next_trigger_at: Some(Utc::now() + chrono::Duration::hours(1)),
                last_triggered_at: None,
                trigger_count: 0,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                deleted_at: None,
                ends_at: None,
                max_runs: None,
                stop_when: None,
                stop_reason: None,
                budget: None,
                check: None,
            };
            self.schedules.lock().unwrap().push(schedule.clone());
            Ok(schedule)
        }

        async fn cancel_schedule(
            &self,
            _session_id: SessionId,
            schedule_id: ScheduleId,
        ) -> everruns_contracts::error::Result<SessionSchedule> {
            let mut schedules = self.schedules.lock().unwrap();
            let schedule = schedules
                .iter_mut()
                .find(|s| s.id == schedule_id)
                .ok_or_else(|| {
                    everruns_contracts::error::AgentLoopError::tool("Schedule not found")
                })?;
            schedule.enabled = false;
            Ok(schedule.clone())
        }

        async fn list_schedules(
            &self,
            session_id: SessionId,
        ) -> everruns_contracts::error::Result<Vec<SessionSchedule>> {
            let schedules = self.schedules.lock().unwrap();
            Ok(schedules
                .iter()
                .filter(|s| s.session_id == session_id)
                .cloned()
                .collect())
        }

        async fn count_active_schedules(
            &self,
            session_id: SessionId,
        ) -> everruns_contracts::error::Result<u32> {
            let schedules = self.schedules.lock().unwrap();
            Ok(schedules
                .iter()
                .filter(|s| s.session_id == session_id && s.enabled)
                .count() as u32)
        }

        async fn count_active_org_schedules(&self) -> everruns_contracts::error::Result<u32> {
            let schedules = self.schedules.lock().unwrap();
            Ok(schedules.iter().filter(|s| s.enabled).count() as u32)
        }
    }

    #[tokio::test]
    async fn create_schedule_one_shot() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store));

        let tool = CreateScheduleTool;
        let result = tool
            .execute_with_context(
                json!({
                    "description": "Run backup",
                    "scheduled_at": "2026-02-19T03:00:00Z"
                }),
                &context,
            )
            .await;

        match result {
            ToolExecutionResult::Success(value) => {
                assert_eq!(value["created"], true);
                assert_eq!(value["description"], "Run backup");
                assert_eq!(value["schedule_type"], "oneshot");
            }
            other => panic!("expected success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_schedule_recurring() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store));

        let tool = CreateScheduleTool;
        let result = tool
            .execute_with_context(
                json!({
                    "description": "Check logs",
                    "cron_expression": "0 3 * * *",
                    "max_runs": 5,
                    "stop_when": "the logs show the deploy finished"
                }),
                &context,
            )
            .await;

        match result {
            ToolExecutionResult::Success(value) => {
                assert_eq!(value["created"], true);
                assert_eq!(value["schedule_type"], "recurring");
                assert_eq!(value["cron_expression"], "0 3 * * *");
            }
            other => panic!("expected success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_schedule_requires_an_end_and_stop_condition_for_recurring() {
        let store = MockScheduleStore::new();
        let mut context = ToolContext::new(SessionId::new());
        context.schedule_store = Some(Arc::new(store));

        for (args, expected) in [
            (
                json!({"description": "Poll", "cron_expression": "*/5 * * * *", "stop_when": "done"}),
                "7 days and 96 runs",
            ),
            (
                json!({"description": "Poll", "cron_expression": "*/5 * * * *", "max_runs": 10}),
                "stop_when",
            ),
            (
                json!({"description": "Poll", "cron_expression": "*/5 * * * *", "max_runs": 500, "stop_when": "done"}),
                "limit of 96 runs",
            ),
        ] {
            match CreateScheduleTool
                .execute_with_context(args, &context)
                .await
            {
                ToolExecutionResult::ToolError(msg) => {
                    assert!(msg.contains(expected), "unexpected msg: {msg}");
                }
                other => panic!("expected tool error, got: {other:?}"),
            }
        }
    }

    #[test]
    fn create_schedule_states_its_limits_to_the_model() {
        let tool = CreateScheduleTool;
        assert!(tool.description().contains("96 runs"));
        assert!(tool.description().contains("$2.00"));
        let schema = tool.parameters_schema();
        assert_eq!(schema["properties"]["max_runs"]["maximum"], 96);
        assert!(schema["properties"]["stop_when"].is_object());
        assert!(schema["properties"]["budget_usd"].is_object());
    }

    #[tokio::test]
    async fn create_schedule_rejects_missing_time() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store));

        let tool = CreateScheduleTool;
        let result = tool
            .execute_with_context(json!({"description": "No time"}), &context)
            .await;

        assert!(matches!(result, ToolExecutionResult::ToolError(_)));
    }

    #[tokio::test]
    async fn create_schedule_enforces_max_limit() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store.clone()));

        let tool = CreateScheduleTool;

        // Create 5 schedules
        for i in 0..5 {
            let result = tool
                .execute_with_context(
                    json!({
                        "description": format!("Task {i}"),
                        "scheduled_at": "2026-12-01T00:00:00Z"
                    }),
                    &context,
                )
                .await;
            assert!(matches!(result, ToolExecutionResult::Success(_)));
        }

        // 6th should fail
        let result = tool
            .execute_with_context(
                json!({
                    "description": "Task 6",
                    "scheduled_at": "2026-12-01T00:00:00Z"
                }),
                &context,
            )
            .await;
        assert!(matches!(result, ToolExecutionResult::ToolError(_)));
    }

    #[tokio::test]
    async fn create_schedule_rejects_frequent_cron() {
        // Uses the default minimum interval (300s); the guard restores whatever
        // value the suite was launched with.
        let _g = EnvVarGuard::unset("SESSION_SCHEDULE_MIN_INTERVAL_SECONDS");
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store));

        let tool = CreateScheduleTool;
        let result = tool
            .execute_with_context(
                json!({
                    "description": "Too frequent",
                    "cron_expression": "* * * * *",
                    "max_runs": 3,
                    "stop_when": "done"
                }),
                &context,
            )
            .await;

        match result {
            ToolExecutionResult::ToolError(msg) => {
                assert!(msg.contains("no more than once"), "unexpected msg: {msg}");
            }
            other => panic!("expected tool error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_schedule_enforces_per_org_cap() {
        // Uses the DEFAULT per-org cap rather than lowering it, so we don't set a
        // value other parallel CreateScheduleTool tests would read mid-run; the
        // guard still restores any externally-set value on drop. Fill the cap
        // across many sessions (5 each, under the per-session cap) so the per-org
        // cap, not the per-session cap, is what rejects the final create.
        let _g = EnvVarGuard::unset("RESOURCE_LIMIT_MAX_SESSION_SCHEDULES_PER_ORG");
        let cap = everruns_core::session_schedule::DEFAULT_MAX_SCHEDULES_PER_ORG as usize;

        let store = MockScheduleStore::new();
        let tool = CreateScheduleTool;
        let one_shot = json!({"description": "x", "scheduled_at": "2026-12-01T00:00:00Z"});

        let mut created = 0usize;
        while created < cap {
            let mut ctx = ToolContext::new(SessionId::new());
            ctx.schedule_store = Some(Arc::new(store.clone()));
            for _ in 0..everruns_core::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION {
                if created >= cap {
                    break;
                }
                let r = tool.execute_with_context(one_shot.clone(), &ctx).await;
                assert!(
                    matches!(r, ToolExecutionResult::Success(_)),
                    "create #{created} should succeed, got {r:?}"
                );
                created += 1;
            }
        }

        // Org is at the cap; a create in a fresh session is rejected org-wide even
        // though that session is empty (well under the per-session cap).
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.schedule_store = Some(Arc::new(store.clone()));
        match tool.execute_with_context(one_shot, &ctx).await {
            ToolExecutionResult::ToolError(msg) => {
                assert!(msg.contains("per org"), "unexpected msg: {msg}");
            }
            other => panic!("expected tool error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_schedule_works() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store.clone()));

        // Create a schedule first
        let schedule = store
            .create_schedule(
                session_id,
                "test".to_string(),
                None,
                Some(Utc::now() + chrono::Duration::hours(1)),
                "UTC".to_string(),
            )
            .await
            .unwrap();

        let tool = CancelScheduleTool;
        let result = tool
            .execute_with_context(json!({"schedule_id": schedule.id.to_string()}), &context)
            .await;

        match result {
            ToolExecutionResult::Success(value) => {
                assert_eq!(value["cancelled"], true);
                assert_eq!(value["enabled"], false);
            }
            other => panic!("expected success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_schedules_works() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store.clone()));

        // Create 2 schedules
        store
            .create_schedule(
                session_id,
                "first".to_string(),
                None,
                Some(Utc::now() + chrono::Duration::hours(1)),
                "UTC".to_string(),
            )
            .await
            .unwrap();
        store
            .create_schedule(
                session_id,
                "second".to_string(),
                Some("0 * * * *".to_string()),
                None,
                "UTC".to_string(),
            )
            .await
            .unwrap();

        let tool = ListSchedulesTool;
        let result = tool.execute_with_context(json!({}), &context).await;

        match result {
            ToolExecutionResult::Success(value) => {
                assert_eq!(value["total"], 2);
                assert_eq!(value["schedules"].as_array().unwrap().len(), 2);
            }
            other => panic!("expected success, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn finished_schedules_are_listed_only_on_request() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store.clone()));
        let mut finished_id = None;
        for name in ["live", "done"] {
            let schedule = store
                .create_schedule(
                    session_id,
                    name.to_string(),
                    None,
                    Some(Utc::now() + chrono::Duration::hours(1)),
                    "UTC".to_string(),
                )
                .await
                .unwrap();
            finished_id = Some(schedule.id);
        }
        store
            .cancel_schedule(session_id, finished_id.unwrap())
            .await
            .unwrap();

        let tool = ListSchedulesTool;
        let ToolExecutionResult::Success(value) =
            tool.execute_with_context(json!({}), &context).await
        else {
            panic!("expected success");
        };
        assert_eq!(value["total"], 1);
        assert_eq!(value["finished_total"], 1);
        assert_eq!(value["schedules"][0]["description"], "live");
        assert_eq!(value["schedules"].as_array().unwrap().len(), 1);

        let ToolExecutionResult::Success(value) = tool
            .execute_with_context(json!({"include_finished": true}), &context)
            .await
        else {
            panic!("expected success");
        };
        assert_eq!(value["schedules"].as_array().unwrap().len(), 2);
        assert_eq!(value["schedules"][1]["description"], "done");
    }

    #[tokio::test]
    async fn schedules_stopped_by_the_system_stay_listed() {
        let store = MockScheduleStore::new();
        let session_id = SessionId::new();
        let mut context = ToolContext::new(session_id);
        context.schedule_store = Some(Arc::new(store.clone()));
        for name in ["out of budget", "ended"] {
            store
                .create_schedule(
                    session_id,
                    name.to_string(),
                    None,
                    Some(Utc::now() + chrono::Duration::hours(1)),
                    "UTC".to_string(),
                )
                .await
                .unwrap();
        }
        {
            let mut schedules = store.schedules.lock().unwrap();
            for (schedule, reason) in schedules
                .iter_mut()
                .zip([stop_reason::BUDGET_EXHAUSTED, stop_reason::ENDED])
            {
                schedule.enabled = false;
                schedule.stop_reason = Some(reason.to_string());
            }
        }

        let ToolExecutionResult::Success(value) = ListSchedulesTool
            .execute_with_context(json!({}), &context)
            .await
        else {
            panic!("expected success");
        };
        let listed = value["schedules"].as_array().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["description"], "out of budget");
        assert_eq!(listed[0]["stop_reason"], "budget_exhausted");
        assert_eq!(value["finished_total"], 1);
    }

    // Metadata/tool-list constants covered by builtin_capabilities_satisfy_registry_invariants.
}
