//! `report_problem`: the agent tells the people behind it that its task or
//! environment is broken.
//!
//! Decision (2026-12-09, "Unhobbling agent harnesses"): an unattended agent
//! (a schedule, a Slack channel, a trigger) that hits a credential that does
//! not work, a missing file or a tool that fails silently could only say so
//! in an answer nobody reads. This tool emits `agent.problem_reported`; the
//! control plane opens a Health issue for the session, on either data plane.
//!
//! The tool has no other effect, so it cannot fail on anything but its
//! arguments. Without an event emitter (a bare test host) the report is
//! still accepted: the call itself stays in the session's history.

use crate::builtins::tool_narration::{ToolNarrationContext, ToolNarrationPhase, generic_phrase};
use crate::builtins::tool_types::{ToolCall, ToolHints};
use crate::builtins::tools::{Tool, ToolExecutionResult};
use crate::tool_context::ToolContext;
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::events::{AgentProblemReportedData, EventRequest, ProblemKind};
use serde_json::{Value, json};

/// Longer text is rejected, not cut, so the agent can say it again shorter.
const MAX_SUMMARY_CHARS: usize = 400;
const MAX_TOOL_CHARS: usize = 128;

pub struct ReportProblemTool;

#[async_trait]
impl Tool for ReportProblemTool {
    fn narrate(
        &self,
        _tool_call: &ToolCall,
        phase: ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: ToolNarrationContext<'_>,
    ) -> Option<String> {
        let (started, completed, failed) = if locale.is_some_and(|l| l.starts_with("uk")) {
            (
                "Повідомляю про проблему",
                "Повідомив про проблему",
                "Не вдалося повідомити про проблему",
            )
        } else {
            (
                "Reporting a problem",
                "Reported a problem",
                "Could not report a problem",
            )
        };
        Some(generic_phrase(started, completed, failed, None, phase))
    }

    fn name(&self) -> &str {
        "report_problem"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Report Problem")
    }

    fn description(&self) -> &str {
        "Tell the people who run this agent about a problem with the task or environment that they need to fix: a credential that is missing or refused, a missing file or resource, a tool that errors or fails silently, a broken environment, or instructions that cannot be followed. It opens a Health issue for them. Report each problem once; then work around it if you can, or finish with what you have. Not for ordinary errors you can fix yourself, and not a way to ask the person in the conversation a question."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["credential", "missing_resource", "tool_failure", "environment", "instructions", "other"]
                },
                "summary": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_SUMMARY_CHARS,
                    "description": "What failed and what is needed to fix it (e.g. 'GitHub token returns 401 on every read of acme/api; the connection needs to be re-authorized'). Never include secret values."
                },
                "tool": {
                    "type": "string",
                    "maxLength": MAX_TOOL_CHARS,
                    "description": "The tool the problem concerns, if any."
                }
            },
            "required": ["kind", "summary"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default().with_idempotent(true)
    }

    fn requires_context(&self) -> bool {
        true
    }

    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        match parse(&arguments) {
            Ok(_) => accepted(),
            Err(error) => ToolExecutionResult::tool_error(error),
        }
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let report = match parse(&arguments) {
            Ok(report) => report,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };
        if let (Some(emitter), Some(event_context)) =
            (&context.event_emitter, &context.event_context)
            && let Err(error) = emitter
                .emit(EventRequest::new(
                    context.session_id,
                    event_context.clone(),
                    report,
                ))
                .await
        {
            // The report must not be lost silently: tell the agent so it can
            // put the problem in its answer instead.
            tracing::warn!(error = %error.with_causes(), "could not emit agent.problem_reported");
            return ToolExecutionResult::tool_error(
                "The report could not be delivered. Describe the problem in your answer instead.",
            );
        }
        accepted()
    }
}

fn accepted() -> ToolExecutionResult {
    ToolExecutionResult::success(json!({
        "status": "reported",
        "next": "Work around the problem if you can, or finish with what you have."
    }))
}

fn parse(arguments: &Value) -> Result<AgentProblemReportedData, String> {
    let kind = match arguments.get("kind").and_then(Value::as_str) {
        Some(kind) => serde_json::from_value::<ProblemKind>(Value::String(kind.to_string()))
            .map_err(|_| {
                format!(
                    "Unknown kind '{kind}': use credential, missing_resource, tool_failure, environment, instructions or other."
                )
            })?,
        None => return Err("Missing 'kind'.".to_string()),
    };
    let summary = arguments
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if summary.is_empty() {
        return Err("Missing 'summary': say what failed and what is needed.".to_string());
    }
    if summary.chars().count() > MAX_SUMMARY_CHARS {
        return Err(format!(
            "'summary' is over {MAX_SUMMARY_CHARS} characters; keep it to what failed and what is needed."
        ));
    }
    let tool = match arguments.get("tool") {
        None | Some(Value::Null) => None,
        Some(Value::String(tool)) if tool.trim().is_empty() => None,
        Some(Value::String(tool)) if tool.chars().count() <= MAX_TOOL_CHARS => {
            Some(tool.trim().to_string())
        }
        Some(Value::String(_)) => {
            return Err(format!("'tool' is over {MAX_TOOL_CHARS} characters."));
        }
        Some(_) => return Err("'tool' must be a string.".to_string()),
    };
    Ok(AgentProblemReportedData {
        kind,
        summary: summary.to_string(),
        tool,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_complete_report_is_accepted() {
        let result = ReportProblemTool
            .execute(json!({
                "kind": "credential",
                "summary": "GitHub token returns 401; re-authorize the connection.",
                "tool": "github_get_file"
            }))
            .await;
        assert!(result.is_success(), "{result:?}");
    }

    #[test]
    fn a_report_parses_into_the_event() {
        let report = parse(&json!({
            "kind": "tool_failure",
            "summary": "  web_fetch returns empty bodies  ",
            "tool": " "
        }))
        .unwrap();
        assert_eq!(report.kind, ProblemKind::ToolFailure);
        assert_eq!(report.summary, "web_fetch returns empty bodies");
        assert_eq!(report.tool, None);
    }

    #[tokio::test]
    async fn a_report_nobody_could_act_on_is_refused_with_a_reason() {
        for (arguments, needle) in [
            (json!({ "summary": "x" }), "Missing 'kind'"),
            (json!({ "kind": "weather", "summary": "x" }), "Unknown kind"),
            (json!({ "kind": "other" }), "Missing 'summary'"),
            (
                json!({ "kind": "other", "summary": " " }),
                "Missing 'summary'",
            ),
            (
                json!({ "kind": "other", "summary": "x".repeat(401) }),
                "over 400",
            ),
            (
                json!({ "kind": "other", "summary": "x", "tool": 3 }),
                "must be a string",
            ),
        ] {
            match ReportProblemTool.execute(arguments).await {
                ToolExecutionResult::ToolError(error) => assert!(error.contains(needle), "{error}"),
                other => panic!("expected a tool error for {needle}, got {other:?}"),
            }
        }
    }
}
