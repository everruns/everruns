//! Real-server regression for background scheduler and timeout sweep wiring.
//!
//! This is a dedicated single-test binary because the production builder reads
//! process environment. The synchronous test installs that environment before
//! constructing the server runtime, so no test or runtime thread can observe partial config.

mod test_harness;

use chrono::Utc;
use everruns_contracts::typed_id::{PrincipalId, SessionId};
use everruns_core::DEFAULT_ORG_ID;
use everruns_server::app_builder::{ServerAppBuilder, ServerContext};
use everruns_server::domains::sessions::record::SessionSource;
use everruns_server::server::ServerConfig;
use everruns_server::storage::CreateSessionScheduleRow;
use everruns_server::storage::StorageBackend;
use everruns_server::storage::{
    CreateEventRow, CreateHarnessRow, CreatePrincipalRow, CreateSessionRow, UpdateSession,
};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use uuid::Uuid;

fn configure_server_environment(database_url: &str) {
    // SAFETY: this integration binary contains one synchronous test. It sets
    // every variable before constructing the server runtime, and no sibling test can run in
    // this process.
    unsafe {
        std::env::set_var("DATABASE_URL", database_url);
        std::env::set_var("DATABASE_POOL_MAX", "4");
        std::env::set_var("DATABASE_POOL_MIN", "1");
        std::env::set_var("DATABASE_ACQUIRE_TIMEOUT_SECS", "1");
        std::env::set_var("DATABASE_BACKGROUND_POOL_MAX", "8");
        std::env::set_var("DATABASE_BACKGROUND_ACQUIRE_TIMEOUT_SECS", "10");
        std::env::set_var("DEPLOYMENT_GRADE", "dev");
        std::env::set_var("AUTH_MODE", "none");
        std::env::set_var("WORKER_GRPC_AUTH_TOKEN", "background-sweep-wiring-test");
        std::env::set_var("TOOL_RESULT_TIMEOUT_SECS", "0");
        // Production waits 15s/30s for the first scheduler poll and timeout
        // sweep; the wiring under test is the same at 1s.
        std::env::set_var("SESSION_SCHEDULER_POLL_INTERVAL_SECS", "1");
        std::env::set_var("TOOL_RESULT_TIMEOUT_SWEEP_INTERVAL_SECS", "1");
    }
}

async fn saturate(
    pool: &sqlx::PgPool,
    count: usize,
) -> Vec<sqlx::pool::PoolConnection<sqlx::Postgres>> {
    let mut held = Vec::new();
    for _ in 0..count {
        held.push(
            pool.acquire()
                .await
                .expect("request burst should fill an idle pool"),
        );
    }
    held
}

async fn start_real_server() -> (JoinHandle<anyhow::Result<()>>, ServerContext) {
    let config = ServerConfig {
        dev_mode: false,
        no_migrations: true,
        api_prefix: String::new(),
        cors_origins: vec![],
        addr: "127.0.0.1:0".to_string(),
        grpc_addr: "127.0.0.1:0".to_string(),
    };
    let (context_tx, context_rx) = tokio::sync::oneshot::channel();
    let mut server = tokio::spawn(
        ServerAppBuilder::new(config)
            .background_task(move |context| async move {
                let _ = context_tx.send(context);
                futures::future::pending::<()>().await;
            })
            .run(),
    );
    let context = tokio::select! {
        context = context_rx => context.expect("server context sender dropped"),
        result = &mut server => panic!("server exited during startup: {result:?}"),
        _ = tokio::time::sleep(Duration::from_secs(30)) => panic!("server startup timed out"),
    };
    (server, context)
}

async fn create_test_session(
    db: &Arc<StorageBackend>,
    label: &str,
) -> everruns_server::storage::SessionRow {
    let principal_id = PrincipalId::new();
    db.create_principal(CreatePrincipalRow {
        id: principal_id,
        org_id: DEFAULT_ORG_ID,
        kind: "organization".to_string(),
        subject_id: Some(Uuid::now_v7()),
        parent_principal_id: None,
        resolved_user_id: None,
        metadata: json!({ "source": "background_sweep_wiring_test" }),
    })
    .await
    .expect("create test principal");
    let harness = db
        .create_harness(
            DEFAULT_ORG_ID,
            CreateHarnessRow {
                localizations: Default::default(),
                name: format!("{label}-{}", Uuid::now_v7()),
                display_name: Some("Background sweep wiring".to_string()),
                icon: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: json!([]),
                system_prompt: Some("Test background execution.".to_string()),
                parent_harness_id: None,
                default_model_id: None,
                tags: vec![],
                initial_files: json!([]),
                mcp_servers: json!({}),
                network_access: None,
                embedder_metadata: json!({}),
                is_built_in: false,
            },
        )
        .await
        .expect("create test harness");
    db.create_session(CreateSessionRow {
        helper_model_binding: None,
        mcp_creator: None,
        playground_user_id: None,
        source: SessionSource::Api,
        workspace_id: None,
        org_id: DEFAULT_ORG_ID,

        channel_id: None,
        trigger_id: None,
        harness_id: Some(harness.id),
        agent_id: None,
        agent_revision: None,
        actor_id: None,
        owner_principal_id: principal_id,
        resolved_owner_user_id: None,
        title: Some(label.to_string()),
        locale: None,
        tags: vec![],
        model_id: None,
        capabilities: json!([]),
        tools: json!([]),
        mcp_servers: json!({}),
        system_prompt: None,
        initial_files: json!([]),
        hints: None,
        network_access: None,
        max_iterations: None,
        parallel_tool_calls: None,
        blueprint_id: None,
        blueprint_config: None,
        parent_session_id: None,
        budget_root_session_id: None,
    })
    .await
    .expect("create test session")
}

async fn wait_for_server_sweeps(
    pool: &sqlx::PgPool,
    schedule_id: Uuid,
    scheduled_session_id: SessionId,
    timeout_session_id: SessionId,
    tool_call_id: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let outcomes: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
            r#"
            SELECT
                EXISTS(
                    SELECT 1 FROM session_schedules
                    WHERE id = $1 AND trigger_count = 1 AND enabled = false
                ),
                EXISTS(
                    SELECT 1 FROM events
                    WHERE session_id = $2 AND event_type = 'input.message'
                ),
                EXISTS(
                    SELECT 1 FROM session_actors
                    WHERE session_id = $2 AND runnable_since IS NOT NULL
                ),
                EXISTS(
                    SELECT 1 FROM events
                    WHERE session_id = $3
                      AND event_type = 'tool.completed'
                      AND data->>'tool_call_id' = $4
                ),
                EXISTS(
                    SELECT 1 FROM session_actors
                    WHERE session_id = $3 AND runnable_since IS NOT NULL
                ),
                EXISTS(
                    SELECT 1 FROM sessions
                    WHERE id = $3 AND status = 'active'
                )
            "#,
        )
        .bind(schedule_id)
        .bind(scheduled_session_id.uuid())
        .bind(timeout_session_id.uuid())
        .bind(tool_call_id)
        .fetch_one(pool)
        .await
        .expect("query background sweep outcomes");
        if outcomes == (true, true, true, true, true, true) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "built-in sweep outcomes incomplete: schedule_triggered={}, input_event={}, \
             scheduled_actor_runnable={}, timeout_event={}, resumed_actor_runnable={}, timeout_session_active={}",
            outcomes.0,
            outcomes.1,
            outcomes.2,
            outcomes.3,
            outcomes.4,
            outcomes.5,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_background_sweep_regression(database_url: &str) {
    let (server, context) = start_real_server().await;
    let observer = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .expect("connect observer pool");

    let scheduled_session = create_test_session(&context.db, "scheduled-background").await;
    let schedule = context
        .db
        .create_session_schedule(CreateSessionScheduleRow {
            org_id: DEFAULT_ORG_ID,
            session_id: scheduled_session.id,
            owner_principal_id: scheduled_session.owner_principal_id,
            resolved_owner_user_id: scheduled_session.resolved_owner_user_id,
            description: "Run from the reserved pool".to_string(),
            cron_expression: None,
            scheduled_at: Some(Utc::now() - chrono::Duration::minutes(1)),
            timezone: "UTC".to_string(),
            next_trigger_at: Some(Utc::now() - chrono::Duration::days(3650)),
            ends_at: None,
            max_runs: None,
            stop_when: None,
        })
        .await
        .expect("create overdue schedule");

    let timeout_session = create_test_session(&context.db, "timeout-background").await;
    context
        .db
        .update_session(
            DEFAULT_ORG_ID,
            timeout_session.id,
            UpdateSession {
                status: Some("waiting_for_tool_results".to_string()),
                ..Default::default()
            },
        )
        .await
        .expect("park session")
        .expect("session exists");
    let tool_call_id = format!("call_{}", Uuid::now_v7());
    context
        .db
        .create_event(CreateEventRow {
            session_id: timeout_session.id,
            event_type: "tool.call_requested".to_string(),
            ts: Utc::now() - chrono::Duration::minutes(10),
            context: json!({}),
            data: json!({
                "tool_calls": [{
                    "id": tool_call_id,
                    "name": "client_tool",
                    "arguments": {}
                }]
            }),
            metadata: None,
            tags: None,
        })
        .await
        .expect("record pending client tool call");

    let _burst = saturate(context.db.pool(), 4).await;
    let request_error = context
        .db
        .get_session(DEFAULT_ORG_ID, scheduled_session.id)
        .await
        .expect_err("request-backed reads must remain subject to saturation");
    assert!(
        request_error.to_string().contains("pool timed out"),
        "expected request-pool timeout, got {request_error}"
    );
    wait_for_server_sweeps(
        &observer,
        schedule.id.uuid(),
        scheduled_session.id,
        timeout_session.id,
        &tool_call_id,
    )
    .await;

    // No worker runs here, yet the control plane activities a worker used to
    // claim still run: the server's cluster job pool takes them.
    wait_for_control_plane_activity(&observer, database_url).await;

    server.abort();
    let _ = server.await;
}

/// Enqueue a leased-resource sweep, as its minute schedule does, and wait
/// for the server (no worker anywhere) to complete it.
async fn wait_for_control_plane_activity(observer: &sqlx::PgPool, database_url: &str) {
    use everruns_durable::{
        ActivityOptions, PostgresWorkflowEventStore, TaskDefinition, TaskQueue,
    };
    let store_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .expect("connect durable store pool");
    let task_id = PostgresWorkflowEventStore::new(store_pool)
        .enqueue_task(TaskDefinition {
            workflow_id: None,
            activity_id: format!("leased-resource-cleanup-{}", Uuid::now_v7()),
            activity_type: "leased_resource_cleanup".to_string(),
            input: json!({ "batch_size": 25, "stale_after_seconds": 300, "retry_after_seconds": 60 }),
            options: ActivityOptions::default(),
        })
        .await
        .expect("enqueue leased-resource sweep");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status: String =
            sqlx::query_scalar("SELECT status FROM durable_task_queue WHERE id = $1")
                .bind(task_id)
                .fetch_one(observer)
                .await
                .expect("read sweep task");
        if status == "completed" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "leased-resource sweep was not run without a worker (status {status})"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[test]
fn built_in_background_sweeps_survive_a_saturated_request_pool() {
    let database = test_harness::database_before_server_environment();
    configure_server_environment(database.url());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build Tokio runtime")
        .block_on(run_background_sweep_regression(database.url()));
}
