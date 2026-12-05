//! PostgreSQL contracts for the org-wide Sandbox fleet (migration 175): the
//! lifecycle log, history that outlives its Session, attention reasons,
//! retention, and the idle sweep.

use chrono::{Duration, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use everruns_capabilities::sandbox_state::SandboxStateStore;
use everruns_contracts::session_sandbox::{
    SessionSandboxInstance, SessionSandboxState, SessionSandboxStatus,
};
use everruns_core::DEFAULT_ORG_ID;
use everruns_server::background::sandbox_idle_sweep::{
    expired_paused_sandbox_sessions, overdue_idle_sandbox_sessions,
};
use everruns_server::domains::sandbox_templates::record::{
    ResolvedSandboxSpec, SandboxBootstrap, SandboxContainmentSpec, SandboxDurability,
    SandboxLifecycle, SandboxNetworkPolicy, SandboxTargetSpec,
};
use everruns_server::domains::sandboxes::events;
use everruns_server::domains::session_sandbox::plane::{idle_handled, idle_on_data_planes};
use everruns_server::storage::backend::sandbox_fleet::SandboxFleetFilter;
use everruns_server::storage::{Database, PgSandboxCheckpointStore, StorageBackend};

use crate::repository_conformance_test::{create_test_principal, session_input};
use crate::test_harness::get_database_url;

fn managed_spec() -> ResolvedSandboxSpec {
    ResolvedSandboxSpec {
        template_revision_id: None,
        target: SandboxTargetSpec::managed("daytona"),
        containment: SandboxContainmentSpec {
            network: SandboxNetworkPolicy::Allow,
            ..SandboxContainmentSpec::isolated()
        },
        durability: SandboxDurability::Checkpointed,
        lifecycle: SandboxLifecycle::default(),
        bootstrap: SandboxBootstrap::default(),
    }
}

fn state(
    external_id: &str,
    status: SessionSandboxStatus,
    init_error: Option<&str>,
) -> SessionSandboxState {
    let now = Utc::now().to_rfc3339();
    SessionSandboxState {
        sandbox: None,
        provider: "daytona".to_string(),
        status,
        instance: SessionSandboxInstance {
            external_id: external_id.to_string(),
            display_name: None,
            workspace_path: Some("/home/daytona/workspace".to_string()),
            provider_state: json!({}),
            metadata: json!({}),
        },
        init_completed_at: None,
        last_init_error: init_error.map(str::to_string),
        created_at: now.clone(),
        updated_at: now,
    }
}

fn only(ids: &[Uuid]) -> SandboxFleetFilter {
    SandboxFleetFilter {
        ids: Some(ids.to_vec()),
        ..Default::default()
    }
}

async fn setup(
    label: &str,
) -> (
    PgPool,
    StorageBackend,
    everruns_contracts::typed_id::SessionId,
) {
    let pool = PgPool::connect(&get_database_url())
        .await
        .expect("connect to PostgreSQL");
    let backend = StorageBackend::from_database(Database::new(pool.clone()));
    let owner = create_test_principal(&backend, label).await;
    let session = backend
        .create_session(session_input(owner, label))
        .await
        .expect("create session");
    (pool, backend, session.id)
}

/// Every state change is logged, a replaced provider resource counts as a
/// recovery, and deleting the Session keeps the Sandbox as readable history.
#[tokio::test]
async fn sandbox_history_outlives_its_session() {
    let (pool, backend, session_id) = setup("fleet-history").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    let store = PgSandboxCheckpointStore::new(pool.clone());

    let first = store
        .save_state(
            session_id,
            &state("fleet-1", SessionSandboxStatus::Running, None),
            None,
        )
        .await
        .expect("start");
    let paused = store
        .save_state(
            session_id,
            &state("fleet-1", SessionSandboxStatus::Paused, None),
            Some(&first),
        )
        .await
        .expect("pause");
    store
        .save_state(
            session_id,
            &state("fleet-2", SessionSandboxStatus::Running, None),
            Some(&paused),
        )
        .await
        .expect("replace");

    let (rows, total) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &only(&[pinned.id]), 10, 0)
        .await
        .expect("list");
    assert_eq!(total, 1);
    let row = &rows[0];
    assert_eq!(row.fleet_state, "running");
    assert_eq!(row.generation, 2);
    assert_eq!(row.external_id.as_deref(), Some("fleet-2"));
    assert_eq!(row.target_kind.as_deref(), Some("managed"));
    assert_eq!(
        row.session_title.as_deref(),
        Some("conformance-fleet-history")
    );
    assert!(row.attention.is_empty(), "{:?}", row.attention);

    let history = backend
        .list_sandbox_transitions(
            DEFAULT_ORG_ID,
            Some(pinned.id),
            Utc::now() - Duration::hours(1),
            Utc::now() + Duration::seconds(1),
        )
        .await
        .expect("history");
    let states: Vec<(&str, i64)> = history
        .iter()
        .map(|t| (t.state.as_str(), t.generation))
        .collect();
    assert_eq!(
        states,
        vec![("absent", 1), ("ready", 1), ("paused", 1), ("ready", 2)]
    );
    assert!(history.last().unwrap().current);

    let stats = backend
        .sandbox_fleet_aggregates(DEFAULT_ORG_ID, &only(&[pinned.id]))
        .await
        .expect("stats");
    assert_eq!(stats.by_state, vec![("running".to_string(), 1)]);
    assert_eq!(stats.live_by_provider, vec![("daytona".to_string(), 1)]);
    assert_eq!(stats.recoveries_in_window, 1);
    assert_eq!(stats.created_in_window, 1);

    assert!(
        backend
            .delete_session(DEFAULT_ORG_ID, session_id)
            .await
            .expect("delete session")
    );
    let row = backend
        .get_sandbox_fleet_row(DEFAULT_ORG_ID, pinned.id)
        .await
        .expect("get")
        .expect("history survives the Session");
    assert_eq!(row.fleet_state, "deleted");
    assert_eq!(row.session_id, None);
    assert_eq!(
        row.session_title.as_deref(),
        Some("conformance-fleet-history")
    );
    assert!(row.deleted_at.is_some());
    let retired: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
        "SELECT retired_at FROM sandbox_instances WHERE sandbox_id = $1 AND generation = 2",
    )
    .bind(pinned.id)
    .fetch_one(&pool)
    .await
    .expect("instance");
    assert!(retired.is_some());

    let live = SandboxFleetFilter {
        states: Some(vec!["running".into(), "paused".into()]),
        ..only(&[pinned.id])
    };
    let (rows, _) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &live, 10, 0)
        .await
        .expect("live");
    assert!(rows.is_empty(), "deleted Sandboxes are not live");

    // Sandbox records are never purged: a long-deleted Sandbox keeps its row.
    sqlx::query("UPDATE sandboxes SET deleted_at = now() - interval '400 days' WHERE id = $1")
        .bind(pinned.id)
        .execute(&pool)
        .await
        .expect("age");
    assert!(
        backend
            .get_sandbox_fleet_row(DEFAULT_ORG_ID, pinned.id)
            .await
            .expect("get")
            .is_some()
    );
}

/// Attention reasons come from the stored state, and in-process targets stay
/// out of the fleet unless asked for.
#[tokio::test]
async fn attention_reasons_and_in_process_targets() {
    let (pool, backend, session_id) = setup("fleet-attention").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    let store = PgSandboxCheckpointStore::new(pool.clone());
    let started = store
        .save_state(
            session_id,
            &state(
                "fleet-attn",
                SessionSandboxStatus::Running,
                Some("pip exited 1"),
            ),
            None,
        )
        .await
        .expect("start");
    store
        .save_state(
            session_id,
            &state(
                "fleet-attn",
                SessionSandboxStatus::Lost,
                Some("pip exited 1"),
            ),
            Some(&started),
        )
        .await
        .expect("lose");

    let attention = SandboxFleetFilter {
        needs_attention: true,
        ..only(&[pinned.id])
    };
    let (rows, _) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &attention, 10, 0)
        .await
        .expect("attention");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attention, vec!["lost", "init_failed"]);

    // A running Sandbox with no activity for over an hour is flagged idle.
    sqlx::query(
        "UPDATE sandboxes SET observed_state = 'ready', last_activity_at = now() - interval '2 hours' WHERE id = $1",
    )
    .bind(pinned.id)
    .execute(&pool)
    .await
    .expect("age activity");
    let row = backend
        .get_sandbox_fleet_row(DEFAULT_ORG_ID, pinned.id)
        .await
        .expect("get")
        .expect("row");
    assert!(row.attention.contains(&"idle_running".to_string()));

    // A virtual-filesystem Sandbox has no provider resource.
    let owner = create_test_principal(&backend, "fleet-vfs").await;
    let vfs_session = backend
        .create_session(session_input(owner, "fleet-vfs"))
        .await
        .expect("session");
    let vfs = backend
        .pin_primary_sandbox(
            vfs_session.id,
            "default",
            &ResolvedSandboxSpec {
                target: SandboxTargetSpec::vfs("bashkit"),
                ..managed_spec()
            },
        )
        .await
        .expect("pin vfs");
    let (rows, _) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &only(&[vfs.id]), 10, 0)
        .await
        .expect("list");
    assert!(rows.is_empty(), "in-process targets are hidden by default");
    let with_in_process = SandboxFleetFilter {
        include_in_process: true,
        ..only(&[vfs.id])
    };
    let (rows, _) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &with_in_process, 10, 0)
        .await
        .expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].fleet_state, "not_started");
}

/// A failed v2 idle pause can retry even when the session has had no new activity.
#[tokio::test]
async fn v2_idle_pause_retries_failed_legacy_and_recent_attempts() {
    let (pool, backend, session_id) = setup("fleet-v2-idle-retry").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin v2 sandbox");
    let activity: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "INSERT INTO dp_session_summaries
             (session_id, org_id, data_plane_id, agent_id, session_version, status, created_at, last_activity_at)
         VALUES ($1, $2, 'fleet-dp', 'fleet-agent', 1, 'idle', now() - interval '30 minutes',
                 now() - interval '30 minutes')
         RETURNING last_activity_at",
    )
    .bind(session_id.to_string())
    .bind(DEFAULT_ORG_ID)
    .fetch_one(&pool)
    .await
    .expect("store shard summary");

    let eligible = || async {
        idle_on_data_planes(&pool, std::time::Duration::from_secs(60), 1000)
            .await
            .expect("list idle sandbox sessions")
            .iter()
            .any(|(id, _, _)| *id == session_id.uuid())
    };
    let record = |outcome, reason| {
        let event = events::event(
            events::actor::IDLE_SWEEP,
            outcome,
            reason,
            "Fixture outcome",
        )
        .with_detail(serde_json::json!({"idle_activity_micros": activity.timestamp_micros()}));
        let backend = &backend;
        async move {
            backend
                .record_sandbox_event_for_session(session_id.uuid(), &event)
                .await
                .expect("record pause result");
        }
    };

    // Earlier builds advanced the watermark even when a pause failed.
    idle_handled(&pool, session_id.uuid(), activity)
        .await
        .expect("mark legacy attempt");
    assert!(eligible().await);

    record(events::outcome::FAILED, events::reason::PROVIDER_ERROR).await;
    assert!(!eligible().await, "a recent failure cools down");
    sqlx::query(
        "UPDATE sandbox_events SET at = now() - interval '6 minutes' WHERE sandbox_id = $1",
    )
    .bind(pinned.id)
    .execute(&pool)
    .await
    .expect("advance past the retry cooldown");
    assert!(eligible().await, "it retries without new activity");

    record(events::outcome::DONE, events::reason::IDLE_LIMIT).await;
    assert!(!eligible().await, "a successful pause ends this idle spell");
    sqlx::query(
        "UPDATE dp_session_summaries SET last_activity_at = last_activity_at + interval '1 second'
         WHERE session_id = $1",
    )
    .bind(session_id.to_string())
    .execute(&pool)
    .await
    .expect("record new sandbox activity");
    assert!(eligible().await, "new activity starts a new idle spell");
}

/// The v1 idle sweep respects the session state and the pinned idle limit.
#[tokio::test]
async fn idle_sweep_selects_running_sandboxes_past_their_limit() {
    let (pool, backend, session_id) = setup("fleet-idle-sweep").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    PgSandboxCheckpointStore::new(pool.clone())
        .save_state(
            session_id,
            &state("fleet-idle", SessionSandboxStatus::Running, None),
            None,
        )
        .await
        .expect("start");
    let overdue = || async {
        overdue_idle_sandbox_sessions(&pool, std::time::Duration::from_secs(60), 1000)
            .await
            .expect("sweep query")
            .contains(&session_id.uuid())
    };
    let set = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(sql)
                .bind(pinned.id)
                .bind(session_id.uuid())
                .execute(&pool)
                .await
                .expect("update");
        }
    };

    assert!(!overdue().await, "fresh activity is not idle");

    set("UPDATE sandboxes SET last_activity_at = now() - interval '10 minutes', updated_at = now() - interval '10 minutes' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    set("UPDATE sessions SET status = 'idle' WHERE id = $2 AND $1::uuid IS NOT NULL").await;
    assert!(overdue().await, "running past the 180s limit while idle");

    set("UPDATE sessions SET status = 'active' WHERE id = $2 AND $1::uuid IS NOT NULL").await;
    assert!(!overdue().await, "a running turn keeps its Sandbox");
    set("UPDATE sandboxes SET last_activity_at = now() - interval '7 hours' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(
        overdue().await,
        "a turn that left the Sandbox unused for hours is stale"
    );
    set("UPDATE sandboxes SET last_activity_at = now() - interval '10 minutes' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    set("UPDATE sessions SET status = 'idle' WHERE id = $2 AND $1::uuid IS NOT NULL").await;

    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,idle_action}', '\"keep_running\"') WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(!overdue().await, "keep_running is never paused");
    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,idle_action}', '\"checkpoint_and_stop\"') WHERE id = $1 AND $2::uuid IS NOT NULL").await;

    set("UPDATE sandboxes SET observed_state = 'paused' WHERE id = $1 AND $2::uuid IS NOT NULL")
        .await;
    assert!(!overdue().await, "a paused Sandbox is done");
}

/// The v1 passes leave data plane sessions to their own pass, and a failed
/// v1 pause cools down instead of heading every batch.
#[tokio::test]
async fn v1_sweep_skips_data_plane_sessions_and_cools_down_failures() {
    let (pool, backend, session_id) = setup("fleet-v1-sweep-scope").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    sqlx::query(
        "UPDATE sandboxes SET observed_state = 'ready', desired_state = 'ready',
                last_activity_at = now() - interval '10 minutes',
                updated_at = now() - interval '10 minutes'
         WHERE id = $1",
    )
    .bind(pinned.id)
    .execute(&pool)
    .await
    .expect("idle running sandbox");
    sqlx::query("UPDATE sessions SET status = 'idle' WHERE id = $1")
        .bind(session_id.uuid())
        .execute(&pool)
        .await
        .expect("idle session");
    let overdue = || async {
        overdue_idle_sandbox_sessions(&pool, std::time::Duration::from_secs(60), 1000)
            .await
            .expect("sweep query")
            .contains(&session_id.uuid())
    };
    assert!(overdue().await);

    backend
        .record_sandbox_event_for_session(
            session_id.uuid(),
            &events::event(
                events::actor::IDLE_SWEEP,
                events::outcome::FAILED,
                events::reason::PROVIDER_ERROR,
                "Idle pause timed out after 45s.",
            ),
        )
        .await
        .expect("record failure");
    assert!(!overdue().await, "a recent failure cools down");
    sqlx::query(
        "UPDATE sandbox_events SET at = now() - interval '6 minutes' WHERE sandbox_id = $1",
    )
    .bind(pinned.id)
    .execute(&pool)
    .await
    .expect("age the failure");
    assert!(overdue().await, "it retries after the cooldown");

    sqlx::query(
        "INSERT INTO dp_session_summaries
             (session_id, org_id, data_plane_id, agent_id, session_version, status, created_at, last_activity_at)
         VALUES ($1, $2, 'fleet-dp', 'fleet-agent', 1, 'idle', now(), now() - interval '1 minute')",
    )
    .bind(session_id.to_string())
    .bind(DEFAULT_ORG_ID)
    .execute(&pool)
    .await
    .expect("move to a data plane");
    assert!(!overdue().await, "a data plane session is the v2 pass's");

    let (rows, _) = backend
        .list_sandbox_fleet(DEFAULT_ORG_ID, &only(&[pinned.id]), 10, 0)
        .await
        .expect("list");
    assert!(
        rows[0].last_activity_at > Some(Utc::now() - Duration::minutes(2)),
        "the fleet shows the shard's activity"
    );

    sqlx::query(
        "UPDATE sandboxes SET observed_state = 'paused',
                profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,idle_action}', '\"delete\"')
         WHERE id = $1",
    )
    .bind(pinned.id)
    .execute(&pool)
    .await
    .expect("paused, delete on idle");
    assert!(
        !expired_paused_sandbox_sessions(&pool, 1000)
            .await
            .expect("retention query")
            .contains(&session_id.uuid()),
        "v1 retention leaves a data plane session alone"
    );
}

/// The retention sweep picks a paused Sandbox past its lifecycle's
/// `delete_after_seconds` (three days when the snapshot predates the field),
/// and never one whose template keeps paused Sandboxes.
#[tokio::test]
async fn retention_sweep_selects_paused_sandboxes_past_their_limit() {
    let (pool, backend, session_id) = setup("fleet-retention-sweep").await;
    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    PgSandboxCheckpointStore::new(pool.clone())
        .save_state(
            session_id,
            &state("fleet-retention", SessionSandboxStatus::Paused, None),
            None,
        )
        .await
        .expect("pause");
    let expired = || async {
        expired_paused_sandbox_sessions(&pool, 1000)
            .await
            .expect("retention query")
            .contains(&session_id.uuid())
    };
    let set = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(sql)
                .bind(pinned.id)
                .bind(session_id.uuid())
                .execute(&pool)
                .await
                .expect("update");
        }
    };
    set("UPDATE sandboxes SET observed_state = 'paused' WHERE id = $1 AND $2::uuid IS NOT NULL")
        .await;
    set("UPDATE sessions SET status = 'idle' WHERE id = $2 AND $1::uuid IS NOT NULL").await;

    set("UPDATE sandboxes SET last_activity_at = now() - interval '12 hours' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(!expired().await, "twelve hours is within the default day");

    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,idle_action}', '\"delete\"') WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(expired().await, "the delete idle action does not wait");
    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,idle_action}', '\"stop\"') WHERE id = $1 AND $2::uuid IS NOT NULL").await;

    set("UPDATE sandboxes SET last_activity_at = now() - interval '4 days' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(expired().await, "past the default retention");

    set("UPDATE sandboxes SET profile_snapshot = profile_snapshot #- '{lifecycle,delete_after_seconds}' WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(
        expired().await,
        "a snapshot without the field gets the default"
    );

    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,delete_after_seconds}', 'null') WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(!expired().await, "null keeps paused Sandboxes");

    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,delete_after_seconds}', '864000') WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(!expired().await, "a ten-day template keeps it");

    set("UPDATE sandboxes SET profile_snapshot = jsonb_set(profile_snapshot, '{lifecycle,delete_after_seconds}', '3600') WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    set("UPDATE sessions SET status = 'active' WHERE id = $2 AND $1::uuid IS NOT NULL").await;
    assert!(!expired().await, "a running turn keeps its Sandbox");
    set("UPDATE sessions SET status = 'idle' WHERE id = $2 AND $1::uuid IS NOT NULL").await;
    assert!(expired().await);

    set("UPDATE sandboxes SET observed_state = 'ready' WHERE id = $1 AND $2::uuid IS NOT NULL")
        .await;
    assert!(!expired().await, "a running Sandbox is the idle sweep's");

    set("UPDATE sandboxes SET observed_state = 'paused', profile_snapshot = NULL WHERE id = $1 AND $2::uuid IS NOT NULL").await;
    assert!(
        !expired().await,
        "an unprofiled Sandbox would be hard-deleted, losing its history"
    );
}

/// Sandbox events land on the Session's primary Sandbox, secrets in their
/// text are scrubbed, a repeated `skipped` decision writes one row, and the
/// pinned lifecycle reads back for diagnosis.
#[tokio::test]
async fn sandbox_events_record_causes_once() {
    use everruns_server::storage::backend::sandbox_events::NewSandboxEvent;

    let (_pool, backend, session_id) = setup("fleet-events").await;
    let skipped = || {
        NewSandboxEvent::new(
            "idle_sweep",
            "pause",
            "skipped",
            "session_active",
            "Not paused: its session is running a turn.",
        )
    };
    assert!(
        !backend
            .record_sandbox_event_for_session(session_id.uuid(), &skipped())
            .await
            .expect("record"),
        "a Session without a Sandbox records nothing"
    );

    let pinned = backend
        .pin_primary_sandbox(session_id, "build", &managed_spec())
        .await
        .expect("pin");
    let record = |event: NewSandboxEvent| {
        let backend = backend.clone();
        async move {
            backend
                .record_sandbox_event_for_session(session_id.uuid(), &event)
                .await
                .expect("record")
        }
    };
    assert!(record(skipped()).await);
    assert!(!record(skipped()).await, "a repeated skip is one row");
    assert!(
        record(
            NewSandboxEvent::new(
                "idle_sweep",
                "pause",
                "failed",
                "provider_error",
                "Idle pause failed: api_key=sk-abcdefghijklmnopqrstuvwx",
            )
            .with_detail(json!({"proxy": "https://user:pw-secret@egress.example.com"}))
        )
        .await
    );
    assert!(record(skipped()).await, "a skip after another event is new");
    assert!(
        record(NewSandboxEvent::new(
            "idle_sweep",
            "pause",
            "done",
            "idle_limit",
            "Paused"
        ))
        .await
    );
    assert!(
        record(NewSandboxEvent::new(
            "idle_sweep",
            "pause",
            "done",
            "idle_limit",
            "Paused"
        ))
        .await,
        "done is never deduplicated"
    );

    let events = backend
        .list_sandbox_events(
            DEFAULT_ORG_ID,
            pinned.id,
            Utc::now() - Duration::hours(1),
            Utc::now() + Duration::minutes(1),
            100,
        )
        .await
        .expect("list");
    let outcomes: Vec<_> = events.iter().map(|e| e.outcome.as_str()).collect();
    assert_eq!(outcomes, ["skipped", "failed", "skipped", "done", "done"]);
    let failed = &events[1];
    assert!(
        !failed.message.contains("sk-abcdefghijklmnopqrstuvwx"),
        "{}",
        failed.message
    );
    assert!(
        !failed.detail.to_string().contains("pw-secret"),
        "{}",
        failed.detail
    );

    let other_org = backend
        .list_sandbox_events(
            DEFAULT_ORG_ID + 1,
            pinned.id,
            Utc::now() - Duration::hours(1),
            Utc::now() + Duration::minutes(1),
            100,
        )
        .await
        .expect("list");
    assert!(other_org.is_empty(), "events are org-scoped");

    let inputs = backend
        .get_sandbox_lifecycle_inputs(DEFAULT_ORG_ID, pinned.id)
        .await
        .expect("inputs")
        .expect("found");
    assert!(inputs.lifecycle.is_some());
    assert!(inputs.profile.is_some());
}
