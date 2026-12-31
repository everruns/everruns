//! Health issues an agent opens itself with `report_problem`
//! (`agent.problem_reported`): a credential that is refused, a missing
//! resource, a tool that fails silently.
//!
//! Decisions (2026-12-09, "Unhobbling agent harnesses"):
//! - One issue per session, kept open with the latest report as evidence.
//!   The agent saw the problem; nothing here can tell when it is fixed, so
//!   the issue stays open until a person resolves or dismisses it.
//! - The event reaches this listener on both data planes: in process on v1,
//!   through the event tap on v2 (always requested, like
//!   `conversation.message`; reports are rare).
//! - Notifications name the kind and the tool, never the agent's summary:
//!   the people told may not be able to open the session, and the summary
//!   is the agent's words. The summary stays in the issue's evidence, which
//!   the Health page shows to the people who can manage it.
//! - Eval sessions are skipped, as for the behavior detectors.

use super::behavior::observe_session;
use crate::storage::StorageBackend;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::events::{
    AGENT_PROBLEM_REPORTED, AgentProblemReportedData, EventData,
};
use everruns_core::Event;
use std::sync::Arc;

/// An agent reported a problem with its task or environment.
pub const AGENT_REPORTED_PROBLEM: &str = "session.agent_reported_problem";

/// Whether `code` is this module's.
pub fn owns(code: &str) -> bool {
    code == AGENT_REPORTED_PROBLEM
}

/// The issue's evidence for one report.
pub fn evidence(report: &AgentProblemReportedData) -> serde_json::Value {
    let mut evidence = serde_json::json!({
        "kind": report.kind.as_str(),
        "summary": report.summary,
    });
    if let Some(tool) = &report.tool {
        evidence["tool"] = serde_json::Value::String(tool.clone());
    }
    evidence
}

/// Title and body of the issue in `status`.
pub fn copy_for(
    status: &str,
    evidence: &serde_json::Value,
    agent: Option<&str>,
) -> (String, String) {
    if status == "resolved" {
        return (
            "Reported problem resolved".into(),
            "Nothing needs doing.".into(),
        );
    }
    let agent = agent.unwrap_or("An agent");
    let kind = evidence["kind"]
        .as_str()
        .and_then(|kind| {
            serde_json::from_value::<everruns_contracts::runtime::events::ProblemKind>(
                serde_json::Value::String(kind.to_string()),
            )
            .ok()
        })
        .map(|kind| kind.label())
        .unwrap_or("other");
    let tool = evidence["tool"]
        .as_str()
        .map(|tool| format!(" with {tool}"))
        .unwrap_or_default();
    (
        "Agent reported a problem".into(),
        format!(
            "{agent} reported a {kind} problem{tool} that it could not fix itself. Open the issue to read its report, fix what it needs, then resolve the issue."
        ),
    )
}

/// Opens the issue when an agent reports a problem.
pub struct ProblemReportListener {
    db: Arc<StorageBackend>,
}

impl ProblemReportListener {
    pub const NAME: &'static str = "problem_reports";

    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self { db }
    }
}

#[async_trait::async_trait]
impl everruns_core::event_listeners::EventListener for ProblemReportListener {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        Some(vec![AGENT_PROBLEM_REPORTED])
    }

    async fn on_event(&self, event: &Event) {
        let EventData::AgentProblemReported(report) = &event.data else {
            return;
        };
        if let Err(error) = open_issue(&self.db, event, report).await {
            tracing::warn!(session_id = %event.session_id, error = %error.with_causes(), "could not record an agent's problem report");
        }
    }
}

async fn open_issue(
    db: &StorageBackend,
    event: &Event,
    report: &AgentProblemReportedData,
) -> anyhow::Result<()> {
    let Some(session) = db.get_session_unscoped(event.session_id).await? else {
        return Ok(());
    };
    if session.source == "eval" {
        return Ok(());
    }
    observe_session(
        db,
        AGENT_REPORTED_PROBLEM,
        session.org_id,
        event.session_id.uuid(),
        session.agent_id.map(|agent| agent.uuid()),
        evidence(report),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime::events::ProblemKind;

    fn report(tool: Option<&str>) -> AgentProblemReportedData {
        AgentProblemReportedData {
            kind: ProblemKind::Credential,
            summary: "token ghp_secret returns 401".into(),
            tool: tool.map(str::to_string),
        }
    }

    #[test]
    fn the_notification_names_kind_and_tool_but_never_the_summary() {
        let evidence = evidence(&report(Some("github_get_file")));
        let (title, body) = copy_for("open", &evidence, Some("Housekeeping"));
        assert_eq!(title, "Agent reported a problem");
        assert!(
            body.starts_with("Housekeeping reported a credential problem with github_get_file"),
            "{body}"
        );
        assert!(!body.contains("ghp_secret"), "{body}");
        assert_eq!(evidence["summary"], "token ghp_secret returns 401");
    }

    #[test]
    fn a_report_without_a_tool_or_agent_still_reads() {
        let (_, body) = copy_for("open", &evidence(&report(None)), None);
        assert!(
            body.starts_with("An agent reported a credential problem that"),
            "{body}"
        );
        assert_eq!(
            copy_for("resolved", &serde_json::json!({}), None).0,
            "Reported problem resolved"
        );
    }
}
