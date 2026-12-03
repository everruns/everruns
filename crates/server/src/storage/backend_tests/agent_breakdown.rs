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
    let journal: Uuid = sqlx::query_scalar("INSERT INTO usage_journal (org_id, kind, session_id, created_at) VALUES ($1, 'llm_generation', $2, $3) RETURNING id")
        .bind(DEFAULT_ORG_ID).bind(session.uuid()).bind(at).fetch_one(db.database().pool()).await.unwrap();
    sqlx::query("INSERT INTO usage_ledger (journal_id, org_id, session_id, currency, amount, meter_source, basis, created_at) VALUES ($1, $2, $3, 'usd', $4, 'cost', 'provider', $5)")
        .bind(journal).bind(DEFAULT_ORG_ID).bind(session.uuid()).bind(cost).bind(at).execute(db.database().pool()).await.unwrap();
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

#[tokio::test]
async fn sandbox_estimates_follow_the_selected_run_scope_without_changing_model_cost() {
    let db = StorageBackend::test_database();
    let lead = agent(&db, "sandbox-lead").await;
    let worker = agent(&db, "sandbox-worker").await;
    let root = session(&db, lead, None).await;
    let child = session(&db, worker, Some(root)).await;
    let unrelated = session(&db, worker, None).await;
    for (session, amount, basis) in [
        (root, 1.25, "list_price"),
        (child, 0.0, "unpriced"),
        (unrelated, 100.0, "list_price"),
    ] {
        let journal: Uuid = sqlx::query_scalar("INSERT INTO usage_journal (org_id, kind, session_id) VALUES ($1, 'sandbox_time', $2) RETURNING id")
            .bind(DEFAULT_ORG_ID).bind(session.uuid()).fetch_one(db.database().pool()).await.unwrap();
        sqlx::query("INSERT INTO usage_ledger (journal_id, org_id, currency, amount, meter_source, basis) VALUES ($1, $2, 'usd', $3, 'cost', $4)")
            .bind(journal).bind(DEFAULT_ORG_ID).bind(amount).bind(basis).execute(db.database().pool()).await.unwrap();
    }
    let since = Some(Utc::now() - chrono::Duration::days(1));
    let runs = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::Runs, since)
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(find(&runs, "self", None).sandbox_cost_usd, 1.25);
    assert_eq!(
        find(&runs, "agent", Some(worker)).unpriced_sandbox_records,
        1
    );
    assert!(runs.iter().all(|r| r.stats.total_cost_usd == 0.0));
    let own = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::StartedBy, since)
        .await
        .unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].sandbox_cost_usd, 1.25);
    assert_eq!(own[0].unpriced_sandbox_records, 0);
}

#[tokio::test]
async fn recorded_cost_sources_are_extensible_and_include_ledger_attribution_and_partial_components()
 {
    let db = StorageBackend::test_database();
    let lead = agent(&db, "cost-source-lead").await;
    let worker = agent(&db, "cost-source-worker").await;
    let root = session(&db, lead, None).await;
    let child = session(&db, worker, Some(root)).await;
    let independent = session(&db, worker, None).await;
    for (session, kind, amount, partial, journal_scope) in [
        (root, "llm_generation", 1.0, true, true),
        (child, "image_generation", 0.5, false, true),
        (child, "custom_service", 2.0, false, false),
        (independent, "custom_service", 100.0, false, true),
    ] {
        let metadata = if partial {
            serde_json::json!({"source_label":"Provider request", "cost_unknown_components":["container:hosted"]})
        } else {
            serde_json::json!({"source_label":kind})
        };
        let journal: Uuid = sqlx::query_scalar("INSERT INTO usage_journal (org_id, kind, session_id, metadata) VALUES ($1, $2, $3, $4) RETURNING id")
            .bind(DEFAULT_ORG_ID).bind(kind).bind(journal_scope.then_some(session.uuid())).bind(metadata).fetch_one(db.database().pool()).await.unwrap();
        sqlx::query("INSERT INTO usage_ledger (journal_id, org_id, session_id, agent_id, currency, amount, meter_source, basis) VALUES ($1, $2, $3, $5, 'usd', $4, 'cost', 'provider')")
            .bind(journal).bind(DEFAULT_ORG_ID).bind(session.uuid()).bind(amount).bind(if session == root { lead.uuid() } else { worker.uuid() }).execute(db.database().pool()).await.unwrap();
    }
    let runs = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::Runs, None)
        .await
        .unwrap();
    let own = find(&runs, "self", None);
    assert_eq!(own.cost_sources.len(), 1);
    assert_eq!(
        own.cost_sources[0].unpriced_records, 1,
        "known cost does not conceal an unpriced component"
    );
    let child = find(&runs, "agent", Some(worker));
    assert_eq!(child.cost_sources.len(), 2);
    assert_eq!(
        child.cost_sources.iter().map(|s| s.cost_usd).sum::<f64>(),
        2.5,
        "new sources and data-plane ledger attribution work, without independent runs"
    );
    let own = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::StartedBy, None)
        .await
        .unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].cost_sources.len(), 1);
    let daily = db
        .agent_breakdown_daily(
            DEFAULT_ORG_ID,
            lead,
            AgentBreakdownScope::Runs,
            Utc::now() - chrono::Duration::days(1),
            "UTC",
        )
        .await
        .unwrap();
    assert!(
        (daily.iter().map(|row| row.cost_usd).sum::<f64>() - 3.5).abs() < 1e-9,
        "daily costs use the same recorded sources as the totals"
    );
    let summary = db
        .cost_summary(
            DEFAULT_ORG_ID,
            Utc::now() - chrono::Duration::days(1),
            Utc::now(),
            "basis",
            "UTC",
        )
        .await
        .unwrap();
    assert_eq!(summary.iter().map(|r| r.unpriced).sum::<i64>(), 1);
    let since = Utc::now() - chrono::Duration::days(1);
    assert_eq!(
        db.agent_cost_since(DEFAULT_ORG_ID, lead.uuid(), since)
            .await
            .unwrap(),
        (1.0, 1),
        "agent cost keeps ledger attribution and unknown components"
    );
    assert_eq!(
        db.agent_cost_since(DEFAULT_ORG_ID, worker.uuid(), since)
            .await
            .unwrap(),
        (102.5, 0),
        "an agent's cost includes its own independent work and v2 ledger-only usage"
    );
    let filter = crate::storage::costs::CostFilter {
        agent_id: Some(worker.uuid()),
        ..Default::default()
    };
    let summary = db
        .cost_summary_filtered(DEFAULT_ORG_ID, since, Utc::now(), "agent", "UTC", &filter)
        .await
        .unwrap();
    assert_eq!(summary.len(), 1);
    assert!(summary[0].key.is_some());
    assert_eq!(summary[0].amount_usd, 102.5);
    let joint = db
        .cost_breakdown(
            DEFAULT_ORG_ID,
            since,
            Utc::now(),
            "UTC",
            &filter,
            &["agent", "session"],
        )
        .await
        .unwrap();
    assert_eq!(joint.iter().map(|row| row.cost_usd).sum::<f64>(), 102.5);
    assert!(joint.iter().all(|row| row.dimensions["agent"].is_string() && row.dimensions["session"].is_string()));
    let runs = db
        .runs_with_agents_cost(DEFAULT_ORG_ID, since, Utc::now())
        .await
        .unwrap();
    assert_eq!(runs.iter().map(|row| row.cost_usd).sum::<f64>(), 3.5);
}

#[tokio::test]
async fn many_cost_sources_are_bounded_without_dropping_spend() {
    let db = StorageBackend::test_database();
    let lead = agent(&db, "many-cost-sources").await;
    let root = session(&db, lead, None).await;
    sqlx::query("WITH j AS (INSERT INTO usage_journal (org_id, kind, session_id, metadata) SELECT $1, 'custom_service', $2, jsonb_build_object('source_key', 'meter-' || n, 'source_label', 'Meter ' || n) FROM generate_series(1, 105) n RETURNING id, org_id, session_id) INSERT INTO usage_ledger (journal_id, org_id, session_id, currency, amount, meter_source, basis) SELECT id, org_id, session_id, 'usd', 1, 'cost', 'provider' FROM j")
        .bind(DEFAULT_ORG_ID).bind(root.uuid()).execute(db.database().pool()).await.unwrap();
    let groups = db
        .agent_breakdown_groups(DEFAULT_ORG_ID, lead, AgentBreakdownScope::Runs, None)
        .await
        .unwrap();
    let sources = &groups[0].cost_sources;
    assert_eq!(sources.len(), 101);
    assert_eq!(sources.iter().map(|s| s.cost_usd).sum::<f64>(), 105.0);
    let remaining = sources.iter().find(|s| s.key == "aggregate:other").unwrap();
    assert_eq!(remaining.cost_usd, 5.0);
    assert_eq!(remaining.records, 5);
}
