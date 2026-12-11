// Worker link and background loops started by the server (startup phase 7).
//
// Decision: production serves workers over gRPC; DEV_MODE runs one in-process
//   task worker over `DirectWorkerAdapters` instead. Both get the same
//   dependencies from `WorkerLinkDeps`, so a service wired into one is visible
//   in the other.

use crate::background::supervised_task::{RestartPolicy, TaskSupervisor};
use crate::domains::agent_channels::record::slack_provisioning::SlackAppProvisioner;
use crate::domains::session_files::virtual_mount_registry::VirtualMountRegistry;
use crate::storage::{EncryptionService, StorageBackend};
use crate::worker_link::direct_worker_adapters::DirectWorkerAdapters;
use crate::worker_link::grpc_service;
use crate::{domains, services};
use anyhow::{Context, Result};
use everruns_core::host::HostComposition;
use everruns_core::permissions::PermissionResolver;
use everruns_durable::{PostgresWorkflowEventStore, WorkflowEventStore};
use everruns_worker::{TaskWorker, TaskWorkerConfig};
use std::sync::Arc;
use std::time::Duration;

pub(super) fn error_reporter(
    configured: Option<everruns_core::SharedErrorReporter>,
) -> everruns_core::SharedErrorReporter {
    if configured.is_some() {
        tracing::info!("Embedder error reporter installed");
    }
    configured.unwrap_or_else(|| Arc::new(everruns_core::NoopErrorReporter))
}

pub(super) fn spawn_background_tasks(
    supervisor: &mut TaskSupervisor,
    server_context: &super::ServerContext,
    background_tasks: Vec<super::BackgroundTaskFn>,
) {
    for task_fn in background_tasks {
        let ctx = server_context.clone();
        supervisor.track("custom_background_task", tokio::spawn(task_fn(ctx)));
    }
}

/// Services a worker reaches through the server, whichever transport links them.
#[derive(Clone)]
pub(super) struct WorkerLinkDeps {
    pub db: Arc<StorageBackend>,
    pub encryption: Option<Arc<EncryptionService>>,
    pub event_service: Arc<services::EventService>,
    pub runner: Arc<dyn everruns_core::host::TurnBackend>,
    pub host_composition: Arc<HostComposition>,
    pub connector_registry: everruns_contracts::connector::ConnectorRegistry,
    pub provider_resolver: Arc<services::ProviderResolverService>,
    /// The `/v1/platform/providers` service instances, so provider commands a worker
    /// dispatches sync models and invalidate the same resolver cache.
    pub provider_services: crate::domains::providers::ProviderServices,
    pub permission_resolver: Arc<dyn PermissionResolver>,
    pub sqldb_store: Arc<dyn everruns_contracts::session_sqldb::SessionSqlDbStore>,
    pub org_rate_limiter: crate::auth::rate_limit::OrgRateLimiter,
    pub virtual_registry: Arc<VirtualMountRegistry>,
    pub slack_provisioner: Option<Arc<dyn SlackAppProvisioner>>,
    /// The channel host targeted schedule triggers run on.
    pub channels: Option<Arc<crate::channels::host::ServerChannels>>,
}

/// Validate gRPC auth and TLS config, then supervise the worker gRPC server.
pub(super) fn spawn_grpc_server(
    supervisor: &mut TaskSupervisor,
    grpc_addr: &str,
    deps: WorkerLinkDeps,
    task_broadcaster: Option<Arc<crate::live_updates::task_notifications::TaskBroadcaster>>,
) -> Result<()> {
    let grpc_addr: std::net::SocketAddr = grpc_addr
        .parse()
        .context("Invalid SERVER_GRPC_BIND_ADDR/WORKER_GRPC_ADDR")?;
    let grpc_token = grpc_service::require_grpc_auth_token_result()
        .context("Invalid gRPC authentication configuration")?;
    let grpc_tls_config = grpc_service::grpc_server_tls_from_env_result()
        .context("Invalid gRPC TLS configuration")?;
    if let Some(tls) = grpc_tls_config.clone() {
        tonic::transport::Server::builder()
            .tls_config(tls)
            .context("Invalid gRPC TLS configuration")?;
    }

    supervisor.spawn(
        "grpc_server",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || {
            let deps = deps.clone();
            let task_broadcaster = task_broadcaster.clone();
            let grpc_token = grpc_token.clone();
            let grpc_tls_config = grpc_tls_config.clone();

            async move {
                let mut grpc_svc = grpc_service::WorkerServiceImpl::with_virtual_registry(
                    (*deps.event_service).clone(),
                    deps.db,
                    deps.encryption,
                    Some(deps.runner),
                    deps.host_composition.as_ref().clone(),
                    Some(deps.virtual_registry),
                    Some(deps.provider_resolver),
                );
                if let Some(broadcaster) = task_broadcaster {
                    grpc_svc.set_task_broadcaster(broadcaster);
                }
                grpc_svc.set_slack_provisioner(deps.slack_provisioner);
                grpc_svc.set_channels(deps.channels);
                grpc_svc.set_connector_registry(deps.connector_registry);
                grpc_svc.set_permission_resolver(deps.permission_resolver);
                grpc_svc.set_provider_services(deps.provider_services);
                // EVE-1047: the worker and the HTTP routes share one store.
                grpc_svc.set_sqldb_store(deps.sqldb_store);
                grpc_svc.set_org_rate_limiter(Arc::new(deps.org_rate_limiter));
                // THREAT[TM-DURABLE-002]: gRPC unauthenticated access
                // Mitigation: Bearer token auth + optional mTLS validated before spawn.
                let auth_interceptor =
                    grpc_service::GrpcAuthInterceptor::new(Some(grpc_token.clone()));
                tracing::info!("gRPC server listening on {}", grpc_addr);

                let mut builder = grpc_service::grpc_server_builder();
                if let Some(tls) = grpc_tls_config {
                    match builder.tls_config(tls) {
                        Ok(tls_builder) => builder = tls_builder,
                        Err(e) => {
                            tracing::error!(error = %e, "Invalid gRPC TLS configuration");
                            return;
                        }
                    }
                }
                // Workers GET image and file bytes from signed paths on this
                // same endpoint, so bytes never ride inside gRPC messages.
                let routes = grpc_svc.into_routes(grpc_token.clone());
                // Stops last on SIGTERM, after HTTP drained (crate::shutdown).
                let shutdown = crate::shutdown::server_shutdown();
                shutdown.grpc_started();
                if let Err(e) = builder
                    .layer(tonic::service::interceptor::InterceptorLayer::new(
                        auth_interceptor,
                    ))
                    .add_routes(routes)
                    .serve_with_shutdown(grpc_addr, shutdown.stop_grpc().clone().cancelled_owned())
                    .await
                {
                    tracing::error!(error = %e, "gRPC server error");
                }
                shutdown.grpc_stopped();
            }
        },
    );
    Ok(())
}

/// Extra services only the in-process DEV_MODE worker wires directly.
pub(super) struct DevWorkerExtras {
    pub budget_service: Arc<crate::domains::budgets::BudgetService>,
    pub durable_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
    pub connection_resolver:
        Option<Arc<dyn everruns_core::connection_services::UserConnectionResolver>>,
    /// The turn backend's wake-ups for this worker's session actor loop.
    pub actor_wakeups: Option<everruns_worker::actor_runtime::ActorWakeups>,
}

/// DEV MODE: run the task worker in-process over `DirectWorkerAdapters`.
pub(super) fn spawn_dev_task_worker(
    supervisor: &mut TaskSupervisor,
    shared_store: Arc<PostgresWorkflowEventStore>,
    deps: WorkerLinkDeps,
    extras: DevWorkerExtras,
) {
    tracing::info!("DEV MODE: Starting task worker for in-process execution");

    let adapters = direct_adapters(
        deps,
        extras.budget_service,
        extras.durable_store,
        extras.connection_resolver,
    )
    .with_dev_mode_in_memory_compaction_checkpoints();

    let worker_config = TaskWorkerConfig::dev_mode();
    let actor_wakeups = extras.actor_wakeups;
    supervisor.spawn(
        "dev_task_worker",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || {
            let worker_config = worker_config.clone();
            let shared_store = shared_store.clone();
            let adapters = adapters.clone();
            let actor_wakeups = actor_wakeups.clone();
            async move {
                let mut worker = TaskWorker::new(worker_config, shared_store, adapters);
                if let Some(wakeups) = &actor_wakeups {
                    worker = worker.with_actor_wakeups(wakeups);
                }
                if let Err(e) = worker.run().await {
                    tracing::error!(error = %e, "Task worker error");
                }
            }
        },
    );

    tracing::info!("DEV MODE: Task worker started - server is fully functional");
}

/// The adapters agent triggers, scheduled channels and the lease sweep run on
/// in the cluster job pool, so they need no worker (`background::worker_jobs`).
/// They read through the background pool, like every other maintenance job: a
/// saturated request pool must not stop the lease sweep.
pub(super) fn job_adapters(
    deps: &WorkerLinkDeps,
    budget_service: &Arc<crate::domains::budgets::BudgetService>,
    durable_store: &Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
) -> DirectWorkerAdapters {
    let mut deps = deps.clone();
    deps.db = Arc::new(deps.db.for_background());
    direct_adapters(deps, budget_service.clone(), durable_store.clone(), None)
}

/// The control plane's own `WorkerAdapters`: what the DEV_MODE worker runs
/// on, and what the cluster job pool runs the control plane activities on
/// (`background::worker_jobs`).
pub(super) fn direct_adapters(
    deps: WorkerLinkDeps,
    budget_service: Arc<crate::domains::budgets::BudgetService>,
    durable_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
    connection_resolver: Option<
        Arc<dyn everruns_core::connection_services::UserConnectionResolver>,
    >,
) -> DirectWorkerAdapters {
    let db = deps.db.clone();
    let encryption = deps.encryption.clone();
    let host_composition = deps.host_composition.clone();
    let mcp_server_service = Arc::new(
        crate::domains::mcp_servers::McpServerService::with_egress_service(
            db.clone(),
            encryption.clone(),
            host_composition.egress_service(),
        ),
    );
    let session_storage_store: Arc<dyn everruns_core::session_services::SessionStorageStore> = {
        let database = db.database();
        if let Some(enc) = &encryption {
            Arc::new(crate::storage::create_db_session_storage_store(
                database.clone(),
                enc.as_ref().clone(),
            ))
        } else {
            Arc::new(
                crate::storage::create_db_session_storage_store_without_encryption(
                    database.clone(),
                ),
            )
        }
    };

    let adapters = DirectWorkerAdapters::new(
        db,
        deps.event_service,
        deps.provider_resolver,
        mcp_server_service,
        (*host_composition.capability_registry()).clone(),
        host_composition.driver_registry().clone(),
        deps.sqldb_store,
    )
    .with_slack_provisioner(deps.slack_provisioner)
    .with_channels(deps.channels)
    .with_connector_registry(deps.connector_registry)
    .with_budget_service(budget_service)
    .with_encryption(encryption)
    .with_workflow_store(durable_store)
    .with_permission_resolver(deps.permission_resolver)
    .with_provider_services(deps.provider_services)
    .with_utility_llm_service(host_composition.utility_llm_service())
    .with_egress_service(host_composition.egress_service())
    .with_virtual_registry(deps.virtual_registry)
    .with_storage_store(session_storage_store)
    .with_runner(deps.runner)
    .with_vector_store(
        host_composition
            .extension::<everruns_capabilities::VectorStoreExt>()
            .expect("OSS platform definition installs a vector store")
            .0
            .clone(),
    )
    .with_org_rate_limiter(Arc::new(deps.org_rate_limiter));

    // Wire lazy connection resolver (requires encryption for token decryption).
    // Without encryption (e.g. DEV_MODE without SECRETS_ENCRYPTION_KEY) we cannot
    // decrypt stored tokens, so install a no-op resolver instead of leaving the
    // slot empty — `runtime_host::connection_resolver(org_id)` always calls into the
    // adapter at runtime and would otherwise panic.
    let connection_resolver =
        connection_resolver.unwrap_or_else(|| Arc::new(crate::storage::NoopConnectionResolver));
    adapters.with_connection_resolver(connection_resolver)
}

/// Periodic provider model discovery. `MODEL_SYNC_INTERVAL_HOURS=0` disables it.
///
/// Decision: check hourly (first check shortly after start) and sync only the
/// providers whose `last_synced_at` is older than the interval. A plain
/// 24-hour timer restarted with every process, so servers redeployed more
/// than once a day never synced at all.
/// Publish platform agents as Engine definitions as they are edited (data
/// plane v2 step 4), and deliver them to v2 orgs' data planes (step 7).
pub(super) fn spawn_engine_agent_publisher(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
) {
    spawn_data_plane_dispatcher(supervisor, db.clone(), encryption);
    supervisor.spawn(
        "engine_agent_publisher",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || crate::domains::agent_definitions::run_publisher(db.clone()),
    );
}

/// Deliver v2 orgs' config to their data planes (data plane v2 step 7).
/// Idle unless an org is on a data plane.
fn spawn_data_plane_dispatcher(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
) {
    let link = match crate::domains::data_plane::Link::from_env() {
        Ok(link) => link,
        Err(error) => {
            tracing::error!(%error, "data plane link misconfigured; config is not delivered");
            return;
        }
    };
    let cp = crate::domains::data_plane::ControlPlane::new(db, encryption, link);
    if let Some(plane) = crate::domains::data_plane::default_plane::DefaultDataPlane::from_env() {
        let cp = cp.clone();
        supervisor.spawn(
            "default_data_plane",
            RestartPolicy::always_after(Duration::from_secs(5)),
            move || crate::domains::data_plane::default_plane::run(cp.clone(), plane.clone()),
        );
    }
    supervisor.spawn(
        "data_plane_dispatcher",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || crate::domains::data_plane::outbox::run_dispatcher(cp.clone()),
    );
}

pub(super) fn spawn_model_sync(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    driver_registry: Arc<everruns_contracts::driver_registry::DriverRegistry>,
    encryption: Option<Arc<EncryptionService>>,
) {
    let sync_interval_hours: u64 = std::env::var("MODEL_SYNC_INTERVAL_HOURS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(24);

    if sync_interval_hours == 0 {
        tracing::info!("Model sync background task disabled (MODEL_SYNC_INTERVAL_HOURS=0)");
        return;
    }

    let sync_service = Arc::new(domains::models::ModelSyncService::new(
        db,
        driver_registry,
        encryption,
    ));
    let max_age = chrono::Duration::hours(sync_interval_hours as i64);
    let check_every = Duration::from_secs(3600);

    supervisor.spawn(
        "model_sync",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || {
            let sync_service = sync_service.clone();
            async move {
                let mut interval = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(60),
                    check_every,
                );

                tracing::info!(
                    interval_hours = sync_interval_hours,
                    "Started model discovery sync background task"
                );

                loop {
                    interval.tick().await;
                    match sync_service.sync_due(max_age).await {
                        Ok(results) => {
                            for (provider_id, result) in results {
                                log_sync_result(provider_id, result);
                            }
                        }
                        Err(e) => {
                            tracing::error!(error = %e, "Failed to run model sync");
                        }
                    }
                }
            }
        },
    );
}

fn log_sync_result(provider_id: impl std::fmt::Display, result: domains::models::SyncResult) {
    match result {
        domains::models::SyncResult::Success {
            created,
            updated,
            stale,
        } => {
            tracing::info!(
                %provider_id,
                created,
                updated,
                stale,
                "Model sync completed for provider"
            );
        }
        domains::models::SyncResult::NotSupported => {
            tracing::debug!(%provider_id, "Model sync not supported for provider");
        }
        domains::models::SyncResult::Failed { error } => {
            tracing::warn!(%provider_id, %error, "Model sync failed for provider");
        }
    }
}

/// Inputs for the cluster-wide maintenance loops below. They all run on the
/// background pool (EVE-1081) so they never queue behind request traffic.
pub(super) struct MaintenanceDeps {
    pub agent_source_ctx: crate::domains::common::Ctx,
    pub encryption: Option<Arc<EncryptionService>>,
    pub background_db: Arc<StorageBackend>,
    pub background_pool: sqlx::PgPool,
    pub background_runner: Arc<dyn everruns_core::host::TurnBackend>,
    pub background_event_service: Arc<services::EventService>,
    pub background_session_schedule_service:
        Arc<crate::domains::session_schedules::SessionScheduleService>,
    pub event_delivery: crate::live_updates::event_delivery::EventDelivery,
    pub connection_resolver:
        Option<Arc<dyn everruns_core::connection_services::UserConnectionResolver>>,
    pub driver_registry: Arc<everruns_contracts::driver_registry::DriverRegistry>,
    pub session_sandbox_service:
        Option<Arc<crate::domains::session_sandbox::SessionSandboxService>>,
    /// Host egress boundary that monitor probes send through.
    pub egress: Arc<dyn everruns_core::EgressService>,
    /// The channel host, for schedule fires in channel sessions.
    pub channels: Option<Arc<crate::channels::host::ServerChannels>>,
    /// The control plane's adapters the cluster job pool runs agent
    /// triggers, scheduled channels and the lease sweep on.
    /// From [`job_adapters`]; the connection resolver is added here.
    pub worker_jobs: DirectWorkerAdapters,
}

/// Tool result timeouts, the session schedule poller, cluster-once jobs, and
/// reporting. Without a durable store (no scheduler) the tool result backstop
/// runs as a local sweep instead of a cluster job.
pub(super) async fn start_maintenance(
    supervisor: &mut TaskSupervisor,
    deps: MaintenanceDeps,
    cluster_jobs_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
) {
    // -- Tool result timeouts: a durable deadline task per parked turn, plus a backstop sweep --
    let tool_result_timeouts = crate::background::tool_result_timeout::ToolResultTimeouts::new(
        deps.background_db.clone(),
        deps.background_runner.clone(),
        deps.event_delivery.clone(),
    );

    // -- Session schedule poller (both prod and dev) --
    // Monitors with a probe tool run it directly, without an agent turn,
    // under the session's network access list and the host egress boundary.
    let probes = Arc::new(crate::background::monitor_probe::ProbeHost::new(
        deps.background_db.clone(),
        Some(deps.egress.clone()),
    ));
    supervisor.track(
        "session_scheduler",
        crate::background::session_scheduler::spawn_session_scheduler(
            deps.background_db.clone(),
            deps.background_session_schedule_service,
            deps.background_event_service.clone(),
            deps.background_runner,
            Some(probes),
            deps.channels.clone().map(|channels| {
                crate::background::session_scheduler::SchedulerChannels {
                    channels,
                    encryption: deps.encryption.clone(),
                }
            }),
            crate::background::session_scheduler::poll_interval_from_env(),
        ),
    );

    // -- Cluster-once maintenance jobs on durable schedules (crate::background::cluster_jobs) --
    // Blob GC, event and Sandbox history retention, source syncs: one run per cluster
    // per interval, whatever the replica count.
    let mut agent_source_ctx = deps.agent_source_ctx;
    agent_source_ctx.db = deps.background_db.clone();
    let cluster_jobs = vec![
        crate::domains::sandbox_templates::builds::runner::job(
            deps.background_db.clone(),
            deps.encryption.clone(),
        ),
        crate::domains::agents::source::source_sync_job(agent_source_ctx),
        crate::background::actor_history_retention::retention_job(deps.background_pool.clone()),
        crate::background::blob_gc::blob_gc_job(
            deps.background_db.clone(),
            crate::background::blob_gc::BlobGcConfig::from_env(),
        ),
        crate::background::event_retention::retention_job(
            Some(deps.background_pool.clone()),
            crate::background::event_retention::retention_days_from_env(),
        ),
        // Retired: Sandbox records are never purged. Kept disabled so the
        // schedule an earlier version created stops firing.
        crate::background::cluster_jobs::ClusterJob::disabled(
            "sandbox-history-retention",
            "sandbox_history_retention",
        ),
        // Retired: unified Knowledge processing (`knowledge-processing`)
        // replaced the Knowledge index sync. Kept disabled so the schedule an
        // earlier version created stops enqueuing tasks no pool claims.
        crate::background::cluster_jobs::ClusterJob::disabled(
            crate::domains::knowledge_indexes::source_sync::KNOWLEDGE_INDEX_SYNC_SCHEDULE,
            crate::domains::knowledge_indexes::source_sync::KNOWLEDGE_INDEX_SYNC_ACTIVITY,
        ),
        crate::background::sandbox_idle_sweep::idle_sweep_job(
            deps.background_pool.clone(),
            deps.session_sandbox_service.clone(),
        ),
        crate::background::sandbox_status_sync::sync_job(
            deps.background_pool.clone(),
            deps.session_sandbox_service,
        ),
        // Needs the connection resolver to decrypt provider accounts; disabled without one.
        crate::background::sandbox_orphan_scan::orphan_scan_job(
            deps.background_db.clone(),
            deps.connection_resolver.clone(),
        ),
        crate::background::session_trace_backfill::backfill_job(deps.background_db.clone()),
        crate::background::stranded_actor_sweep::sweep_job(deps.background_db.clone()),
        crate::background::sandbox_time_meter::meter_job(Arc::new(
            crate::domains::budgets::BudgetService::new(deps.background_db.clone()),
        )),
        crate::background::monitoring_timeline::sampler_job(deps.background_db.clone()),
        crate::background::monitoring_timeline::backfill_job(deps.background_db.clone()),
        // Unified file collections reuse the GitHub resolver and embeddings drivers.
        crate::domains::knowledge::worker::job(crate::domains::knowledge::KnowledgeService {
            db: deps.background_db.clone(),
            events: None,
            query_session: None,
            encryption: deps.encryption.clone(),
            drivers: deps.driver_registry.clone(),
            connections: deps.connection_resolver.clone(),
        }),
        tool_result_timeouts.backstop_job(),
        crate::domains::agent_definitions::sweep_job(deps.background_db.clone()),
        // Data plane v1 is retired: what it still holds moves to v2 on its own.
        crate::domains::data_plane::retire_v1::job(
            match crate::domains::data_plane::Link::from_env() {
                Ok(link) => Some(crate::domains::data_plane::ControlPlane::new(
                    deps.background_db.clone(),
                    deps.encryption.clone(),
                    link,
                )),
                Err(error) => {
                    tracing::error!(%error, "data plane link misconfigured; v1 orgs are not moved");
                    None
                }
            },
            deps.background_event_service.clone(),
        ),
    ];
    if let Some(store) = cluster_jobs_store {
        let mut tasks = vec![tool_result_timeouts.deadline_task(store.clone())];
        tasks.extend(crate::background::worker_jobs::tasks(
            match deps.connection_resolver.clone() {
                Some(resolver) => deps.worker_jobs.with_connection_resolver(resolver),
                None => deps.worker_jobs,
            },
        ));
        let pool = crate::background::cluster_jobs::start(store, cluster_jobs, tasks).await;
        supervisor.track_optional("cluster_jobs", pool);
    } else {
        let sweep = tool_result_timeouts.spawn_local_sweep();
        supervisor.track("tool_result_sweep", sweep);
    }
}

/// Customer worker credentials are never accepted by the trusted listener.
/// A separate port lets operators expose only this narrow service.
pub(super) fn spawn_custom_worker_server(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    events: Arc<services::EventService>,
) -> Result<()> {
    let address = match std::env::var("CUSTOM_WORKER_GRPC_BIND_ADDR") {
        Ok(address) => address
            .parse::<std::net::SocketAddr>()
            .context("Invalid CUSTOM_WORKER_GRPC_BIND_ADDR")?,
        Err(std::env::VarError::NotPresent) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let tls = grpc_service::grpc_server_tls_from_env_result()?;
    anyhow::ensure!(
        address.ip().is_loopback() || tls.is_some(),
        "Custom worker listener requires TLS when bound outside loopback"
    );
    if let Some(tls) = tls.clone() {
        tonic::transport::Server::builder().tls_config(tls)?;
    }
    supervisor.spawn(
        "custom_worker_grpc",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || {
            let db = db.clone();
            let events = events.clone();
            let tls = tls.clone();
            async move {
                let mut server = grpc_service::grpc_server_builder();
                if let Some(tls) = tls {
                    match server.tls_config(tls) {
                        Ok(configured) => server = configured,
                        Err(error) => {
                            tracing::error!(%error, "Custom worker TLS failed");
                            return;
                        }
                    }
                }
                let service =
                    crate::worker_link::custom_workers::CustomWorkerServiceImpl::new(db, events);
                if let Err(error) = server
                    .add_service(service.into_server())
                    .serve(address)
                    .await
                {
                    tracing::error!(%error, "Custom worker listener failed");
                }
            }
        },
    );
    Ok(())
}

/// The response transport holds only an internal custom-worker credential.
pub(super) fn spawn_external_workers(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    event_service: Arc<services::EventService>,
    encryption: Option<Arc<EncryptionService>>,
    egress: Arc<dyn everruns_core::EgressService>,
) -> Result<()> {
    if crate::domains::external_agents::enabled() {
        let encryption = encryption
            .clone()
            .context("External agents require encryption")?;
        let external_db = db.clone();
        let external_events = event_service.clone();
        supervisor.spawn(
            "external_agents",
            crate::background::supervised_task::RestartPolicy::always_after(
                std::time::Duration::from_secs(5),
            ),
            move || {
                crate::worker_link::custom_workers::http::run(
                    external_db.clone(),
                    external_events.clone(),
                    encryption.clone(),
                    egress.clone(),
                )
            },
        );
    }
    Ok(())
}

/// Recover Application room deliveries under the server task supervisor.
pub(super) fn spawn_application_room_dispatch(
    supervisor: &mut crate::background::supervised_task::TaskSupervisor,
    state: &crate::api::rooms::AppState,
) {
    let db = state.db.clone();
    let sessions = state.session_service.clone();
    let messages = state.message_service.clone();
    let relevance =
        state
            .relevance
            .clone()
            .map(|checker| crate::domains::rooms::wake::RelevanceRun {
                checker,
                sessions: sessions.clone(),
                messages: messages.clone(),
            });
    supervisor.spawn(
        "application_room_dispatch",
        crate::background::supervised_task::RestartPolicy::always_after(
            std::time::Duration::from_secs(1),
        ),
        move || {
            let (db, sessions, messages, relevance) =
                (db.clone(), sessions.clone(), messages.clone(), relevance.clone());
            async move {
                loop {
                    for _ in 0..20 {
                        match crate::domains::rooms::dispatch::tick_with_relevance(
                            &db, &sessions, &messages, relevance.clone(),
                        ).await {
                            Ok(true) => {}
                            Ok(false) => break,
                            Err(error) => {
                                tracing::warn!(%error, "Application room dispatch failed; retrying durable work");
                                break;
                            }
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        },
    );
}

/// DP maintenance is an external stream consumer, independent of worker mode.
pub(super) fn spawn_data_plane_dreaming(
    supervisor: &mut TaskSupervisor,
    deps: WorkerLinkDeps,
    budgets: Arc<crate::domains::budgets::BudgetService>,
) {
    let adapters = DirectWorkerAdapters::new(
        deps.db.clone(),
        deps.event_service,
        deps.provider_resolver,
        Arc::new(
            crate::domains::mcp_servers::McpServerService::with_egress_service(
                deps.db.clone(),
                deps.encryption.clone(),
                deps.host_composition.egress_service(),
            ),
        ),
        (*deps.host_composition.capability_registry()).clone(),
        deps.host_composition.driver_registry().clone(),
        deps.sqldb_store,
    )
    .with_encryption(deps.encryption.clone())
    .with_budget_service(budgets)
    .with_permission_resolver(deps.permission_resolver)
    .with_egress_service(deps.host_composition.egress_service())
    .with_virtual_registry(deps.virtual_registry)
    .with_data_plane_maintenance(None);
    let cp = crate::domains::data_plane::ControlPlane::from_env(deps.db);
    supervisor.spawn(
        "dp_external_dreaming",
        RestartPolicy::always_after(Duration::from_secs(5)),
        move || crate::domains::data_plane::dreaming::run(cp.clone(), adapters.clone()),
    );
}

/// Acknowledged feed records survive API cancellation and process restarts.
/// Both development and production start these workers on the background pool.
pub(super) fn spawn_data_plane_feed(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    listeners: Vec<Arc<dyn everruns_core::EventListener>>,
    egress: Arc<dyn everruns_core::EgressService>,
) {
    let link = match crate::domains::data_plane::Link::from_env() {
        Ok(link) => link,
        Err(error) => {
            tracing::error!(%error, "data plane feed workers unavailable: invalid link configuration");
            return;
        }
    };
    let cp =
        crate::domains::data_plane::ControlPlane::new(db, encryption, link).with_egress(egress);
    // `db` is the background storage: the gate keeps half its pool free.
    let gate = crate::domains::data_plane::feed_worker::FeedGate::for_pool(cp.db.pool());
    let health = (cp.clone(), gate.clone());
    supervisor.spawn(
        "data_plane_health",
        RestartPolicy::always_after(Duration::from_secs(1)),
        move || crate::domains::data_plane::feed_health::run(health.0.clone(), health.1.clone()),
    );
    supervisor.spawn(
        "data_plane_feed",
        RestartPolicy::always_after(Duration::from_secs(1)),
        move || {
            crate::domains::data_plane::feed_worker::run(
                cp.clone(),
                listeners.clone(),
                gate.clone(),
            )
        },
    );
}
