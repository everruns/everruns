//! Agent Stats split by agent (`sessions/agent_breakdown.rs`): groups add up
//! and no session is counted twice.

use super::*;
use crate::storage::repositories::GenerationProvider;
use crate::storage::{AgentBreakdownGroupRow, AgentBreakdownScope};

async fn agent(db: &StorageBackend, name: &str) -> AgentId {
    db.create_agent(
        DEFAULT_ORG_ID,
        CreateAgentRow {
            completion_check: Default::default(),
            localizations: Default::default(),
            public_id: AgentId::new().to_string(),
            name: name.to_string(),
            display_name: Some(format!("{name} display")),
            description: None,
            intro_markdown: None,
            short_description: None,
            starters: serde_json::json!([]),
            system_prompt: String::new(),
            default_model_id: None,
            harness_id: test_harness_id(),
            tags: vec![],
            initial_files: serde_json::json!([]),
            tools: serde_json::json!([]),
            mcp_servers: serde_json::json!({}),
            network_access: None,
            max_iterations: None,
            parallel_tool_calls: None,
            max_output_tokens: None,
            communication: Default::default(),
            environments: None,
            is_built_in: false,
        },
    )
    .await
    .unwrap()
    .id
}

async fn session(db: &StorageBackend, agent: AgentId, parent: Option<SessionId>) -> SessionId {
    let mut input = test_session_input(Some(agent));
    input.parent_session_id = parent;
    db.create_session(input).await.unwrap().id
}

/// One turn and one generation costing `cost`, `days_ago` days back.
async fn work(db: &StorageBackend, session: SessionId, cost: f64, days_ago: i64) {
    let at = Utc::now() - chrono::Duration::days(days_ago);
    db.create_event(CreateEventRow {
        session_id: session,
        event_type: "turn.started".to_string(),
        ts: at,
        context: serde_json::json!({}),
        data: serde_json::json!({}),
        metadata: None,
        tags: None,
    })
    .await
    .unwrap();
    db.create_llm_generation(
        DEFAULT_ORG_ID,
        Some(session.uuid()),
        None,
        None,
        "test-model".to_string(),
        None,
        100,
        10,
        0,
        0,
        Some(cost),
        None,
        None,
        None,
        None,
        GenerationProvider {
            provider_config_id: None,
            managed: false,
        },
        at,
    )
    .await
    .unwrap();
}

fn find<'a>(
    rows: &'a [AgentBreakdownGroupRow],
    kind: &str,
    agent: Option<AgentId>,
) -> &'a AgentBreakdownGroupRow {
    rows.iter()
        .find(|r| r.grp_kind == kind && r.grp_agent == agent.map(|a| a.uuid()))
        .unwrap_or_else(|| panic!("no {kind} group in {rows:?}"))
}

#[tokio::test]
async fn agent_breakdown_splits_runs_and_starters_without_double_counting() {
    let db = StorageBackend::test_database();
    let lead = agent(&db, "lead").await;
    let worker = agent(&db, "worker").await;

    // A lead run: its first session, a copy of the lead, and two worker threads.
    let root = session(&db, lead, None).await;
    let copy = session(&db, lead, Some(root)).await;
    let thread_a = session(&db, worker, Some(root)).await;
    let thread_b = session(&db, worker, Some(root)).await;
    // The worker's own run, started directly.
    let worker_direct = session(&db, worker, None).await;

    work(&db, root, 1.0, 0).await;
    work(&db, copy, 0.5, 0).await;
    work(&db, thread_a, 2.0, 0).await;
    work(&db, thread_b, 3.0, 40).await;
    work(&db, worker_direct, 0.25, 0).await;

    // Whole runs, all time: every session of the lead's run, once.
    let runs = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::Runs, None)
        .await
        .unwrap();
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert_eq!(find(&runs, "self", None).stats.session_count, 1);
    assert_eq!(find(&runs, "copies", None).stats.session_count, 1);
    let workers = find(&runs, "agent", Some(worker));
    assert_eq!(workers.stats.session_count, 2);
    assert_eq!(workers.stats.execution_count, 2);
    let total: i64 = runs.iter().map(|r| r.stats.session_count).sum();
    assert_eq!(
        total, 4,
        "the worker's own run is not part of the lead's runs"
    );

    // Last 30 days: thread_b's work is 40 days old, so it drops out.
    let since = Some(Utc::now() - chrono::Duration::days(30));
    let recent = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::Runs, since)
        .await
        .unwrap();
    let workers = find(&recent, "agent", Some(worker));
    // thread_b was created now, so the session still counts; its old turn does not.
    assert_eq!(workers.stats.execution_count, 1);
    assert!((workers.stats.total_cost_usd - 2.0).abs() < 1e-9);

    // The worker's side: started by the lead, or its own run.
    let started = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, worker, AgentBreakdownScope::StartedBy, None)
        .await
        .unwrap();
    assert_eq!(find(&started, "agent", Some(lead)).stats.session_count, 2);
    assert_eq!(find(&started, "direct", None).stats.session_count, 1);

    // The lead's own sessions are all in its own runs.
    let own = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::StartedBy, None)
        .await
        .unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(find(&own, "direct", None).stats.session_count, 2);

    // Daily rows land on the day of the work, per group.
    let days = db
        .agent_breakdown_daily(
            DEFAULT_ORG_ID,
            lead,
            AgentBreakdownScope::Runs,
            Utc::now() - chrono::Duration::days(7),
            "UTC",
        )
        .await
        .unwrap();
    let worker_cost: f64 = days
        .iter()
        .filter(|d| d.grp_agent == Some(worker.uuid()))
        .map(|d| d.cost_usd)
        .sum();
    assert!((worker_cost - 2.0).abs() < 1e-9, "{days:?}");
    let executions: i64 = days.iter().map(|d| d.executions).sum();
    assert_eq!(executions, 3);

    let names = db
        .agent_breakdown_names(DEFAULT_ORG_ID, &[worker.uuid()])
        .await
        .unwrap();
    assert_eq!(names[0].name, "worker display");
    assert!(!names[0].archived);
}

#[tokio::test]
async fn agent_breakdown_counts_handoffs_by_outcome() {
    let db = StorageBackend::test_database();
    let lead = agent(&db, "handoff-lead").await;
    let root = session(&db, lead, None).await;
    for (state, n) in [("succeeded", 2), ("failed", 1), ("running", 1)] {
        for _ in 0..n {
            sqlx::query(
                "INSERT INTO session_tasks (id, session_id, kind, state, root_session_id) \
                 VALUES ($1, $2, 'assignment', $3, $2)",
            )
            .bind(format!("task_{}", Uuid::now_v7().simple()))
            .bind(root.uuid())
            .bind(state)
            .execute(db.database().pool())
            .await
            .unwrap();
        }
    }
    let counts = db
        .agent_breakdown_handoffs(DEFAULT_ORG_ID, lead, None)
        .await
        .unwrap();
    assert_eq!(
        (counts.finished, counts.not_finished, counts.open),
        (2, 1, 1)
    );
}
