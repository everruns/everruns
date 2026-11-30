mod background;
mod channels;
mod http_layers;
mod integrations;
use integrations::optional_connection_resolver;
mod listeners;
mod pat_scope;
use pat_scope::{PersonalAccessTokenRoutesWrapFn, apply_personal_access_token_routes_wrap};
mod serve;

// Server app builder for composable server configurations
//
// Decision: Builder pattern lets downstream crates compose custom server setups
//   by adding routes, event listeners, migrations, and auth backends.
// Decision: ServerContext exposes shared infrastructure for background tasks.
// Decision: `run()` reads top to bottom as the startup phases. Each phase with
//   more than a screen of wiring lives in its own file:
//   4 event listeners `listeners.rs`; 5 channel states `channels.rs`;
//   6 middleware `http_layers.rs`; 7 worker link and background loops
//   `background.rs` and `health.rs`; 8 the HTTP serve loop `serve.rs`.

use crate::api::sse::{SseConnectionLimits, SseConnectionTracker};
use crate::auth::{self, AuthBackend};
use crate::background::supervised_task::TaskSupervisor;
use crate::live_updates::pg_listener_config::resolve_pg_listener_database_url;
use crate::openapi::ApiDoc;
use crate::server::{ServerConfig, build_router_with_prefix};
use crate::setup::{org_init, seed};
use crate::storage::{EncryptionService, StorageBackend};
use crate::{api, services};
use everruns_core::host::HostComposition;

mod health;

use anyhow::{Context, Result};
use axum::{Json, Router, routing::get};
use everruns_core::{ErrorReporter, EventListener, NoopErrorReporter, SharedErrorReporter};
use everruns_durable::{PostgresWorkflowEventStore, WorkflowEventStore};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use utoipa::OpenApi;

// =========================================================================
// Types
// =========================================================================

type AuthFactoryFn =
    Box<dyn FnOnce(Arc<StorageBackend>, Arc<HostComposition>) -> Arc<dyn AuthBackend> + Send>;

pub(crate) type MigrationFn =
    Box<dyn FnOnce(PgPool) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send>;

type BackgroundTaskFn =
    Box<dyn FnOnce(ServerContext) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

fn spawn_background_tasks(
    supervisor: &mut TaskSupervisor,
    server_context: &ServerContext,
    background_tasks: Vec<BackgroundTaskFn>,
) {
    for task_fn in background_tasks {
        let ctx = server_context.clone();
        supervisor.track("custom_background_task", tokio::spawn(task_fn(ctx)));
    }
}

// =========================================================================
// ServerContext
// =========================================================================

/// Shared infrastructure context passed to custom background tasks.
///
/// Provides access to storage, services, and configuration so extension code
/// can schedule work, emit events, or query the database.
#[derive(Clone)]
pub struct ServerContext {
    pub db: Arc<StorageBackend>,
    pub event_service: Arc<services::EventService>,
    pub event_delivery: crate::live_updates::event_delivery::EventDelivery,
    pub encryption: Option<Arc<EncryptionService>>,
    pub runner: Arc<dyn everruns_core::host::TurnBackend>,
    pub driver_registry: Arc<everruns_contracts::driver_registry::DriverRegistry>,
    pub host_composition: Arc<HostComposition>,
    /// System-wide email sender from the platform profile.
    pub email_sender: Arc<dyn crate::records::email::EmailSender>,
    /// System-wide outbound egress service from the platform profile.
    pub egress_service: Arc<dyn everruns_core::EgressService>,
    /// System-wide utility LLM service from the platform profile.
    pub utility_llm_service: Arc<dyn everruns_core::UtilityLlmService>,
    /// Vendor-neutral embedder-provided error reporter; a no-op unless one is installed.
    pub error_reporter: SharedErrorReporter,
}

// =========================================================================
// ServerAppBuilder
// =========================================================================

/// Builder for composing server applications.
///
/// Allows downstream crates to extend the server with custom auth backends,
/// API routes, event listeners, database migrations, and background tasks.
///
/// # Example
///
/// ```rust,ignore
/// use everruns_server::app_builder::ServerAppBuilder;
/// use everruns_server::server::ServerConfig;
/// use everruns_server::auth::{AuthConfig, BuiltinAuthBackend};
///
/// let auth_config = AuthConfig::from_env();
/// ServerAppBuilder::new(ServerConfig::from_env())
///     .auth(move |db, platform| {
///         Arc::new(BuiltinAuthBackend::new(auth_config, db, platform))
///     })
///     .routes(my_billing_routes())
///     .event_listener(Arc::new(MyAnalyticsListener))
///     .migration(|pool| async move {
///         sqlx::migrate!("./my_migrations").run(&pool).await?;
///         Ok(())
///     })
///     .run()
///     .await?;
/// ```
pub struct ServerAppBuilder {
    config: ServerConfig,
    auth_factory: Option<AuthFactoryFn>,
    channel_auth_verifier: Option<api::channel_auth::ChannelAuthVerifier>,
    host_composition: Option<HostComposition>,
    built_in_harnesses: Option<Vec<crate::domains::harnesses::record::BuiltInHarnessDefinition>>,
    connector_registry: Option<everruns_contracts::connector::ConnectorRegistry>,
    hosted_web_search: Option<everruns_integrations::web_search::HostedWebSearch>,
    email_sender: Option<Arc<dyn crate::records::email::EmailSender>>,
    slack_app_provisioner: Option<
        Arc<dyn crate::domains::agent_channels::record::slack_provisioning::SlackAppProvisioner>,
    >,
    extra_routes: Vec<Router>,
    event_listeners: Vec<Arc<dyn EventListener>>,
    error_reporter: Option<SharedErrorReporter>,
    migrations: Vec<MigrationFn>,
    background_tasks: Vec<BackgroundTaskFn>,
    personal_access_token_routes_wrap: Option<PersonalAccessTokenRoutesWrapFn>,
    org_create_policy: Option<Arc<dyn api::organizations::OrgCreatePolicy>>,
    org_initializers: Vec<Arc<dyn org_init::OrgInitializer>>,
    pat_route_classes: crate::auth::pat_scope::ExtraRouteClasses,
    legacy_api_paths: Vec<String>,
}

impl ServerAppBuilder {
    /// Create a new server app builder with the given configuration.
    pub fn new(config: ServerConfig) -> Self {
        Self {
            config,
            auth_factory: None,
            channel_auth_verifier: None,
            host_composition: None,
            built_in_harnesses: None,
            connector_registry: None,
            hosted_web_search: None,
            email_sender: None,
            slack_app_provisioner: None,
            extra_routes: Vec::new(),
            event_listeners: Vec::new(),
            error_reporter: None,
            migrations: Vec::new(),
            background_tasks: Vec::new(),
            personal_access_token_routes_wrap: None,
            org_create_policy: None,
            org_initializers: Vec::new(),
            pat_route_classes: Default::default(),
            legacy_api_paths: Vec::new(),
        }
    }

    /// Set the authentication backend factory.
    ///
    /// The factory receives the storage backend and the active platform
    /// definition, and returns an auth backend. If not set, the built-in
    /// auth backend is used.
    ///
    /// The platform definition is forwarded so auth handlers can enforce
    /// operator-configured defaults (e.g. the signup harness-seed safety
    /// net in `BuiltinAuthBackend` — see EVE-390).
    pub fn auth(
        mut self,
        factory: impl FnOnce(Arc<StorageBackend>, Arc<HostComposition>) -> Arc<dyn AuthBackend>
        + Send
        + 'static,
    ) -> Self {
        self.auth_factory = Some(Box::new(factory));
        self
    }

    /// Supply a host-owned verifier for Agent API/Work Chat execution and
    /// runtime-auth routes, for example with preloaded OIDC
    /// discovery/keys in an offline embedding. JWT signature, audience, expiry
    /// and channel policy checks still apply. No HTTP or environment switch
    /// enables this override; the default uses the normal SSRF-safe fetcher.
    pub fn channel_auth_verifier(
        mut self,
        verifier: api::channel_auth::ChannelAuthVerifier,
    ) -> Self {
        self.channel_auth_verifier = Some(verifier);
        self
    }

    /// Replace the default OSS runtime surface with an explicit platform definition.
    pub fn host_composition(mut self, host_composition: HostComposition) -> Self {
        self.host_composition = Some(host_composition);
        self
    }

    /// List the deployment's own search in the Web search catalog and plan preview; the
    /// worker offers it through `WebSearchCapability::and_hosted`.
    pub fn hosted_web_search(
        mut self,
        hosted: everruns_integrations::web_search::HostedWebSearch,
    ) -> Self {
        self.hosted_web_search = Some(hosted);
        self
    }

    /// Replace the built-in harness provisioning templates (EVE-881).
    ///
    /// Defaults to the OSS preset (`crate::platform::oss_built_in_harnesses`).
    /// Product provisioning templates are server composition, not part of the
    /// shared `HostComposition` runtime surface.
    pub fn built_in_harnesses(
        mut self,
        harnesses: Vec<crate::domains::harnesses::record::BuiltInHarnessDefinition>,
    ) -> Self {
        self.built_in_harnesses = Some(harnesses);
        self
    }

    /// Add extra API routes merged into the main router.
    ///
    /// Call multiple times to add routes from different modules.
    pub fn routes(mut self, routes: Router) -> Self {
        self.extra_routes.push(routes);
        self
    }

    /// Add an event listener that receives all domain events.
    ///
    /// Built-in listeners (OTel, usage tracking) are always included.
    /// Custom listeners are appended after the built-in ones.
    pub fn event_listener(mut self, listener: Arc<dyn EventListener>) -> Self {
        self.event_listeners.push(listener);
        self
    }

    /// Install a vendor-neutral error reporter.
    ///
    /// Wrappers that integrate Sentry, Datadog, Rollbar, etc. implement
    /// `ErrorReporter` and install it here. OSS never imports vendor SDKs;
    /// the reporter is the only contact surface.
    pub fn error_reporter(mut self, reporter: Arc<dyn ErrorReporter>) -> Self {
        self.error_reporter = Some(reporter);
        self
    }

    /// Add a database migration callback that runs after built-in migrations.
    ///
    /// Only runs in production mode (PostgreSQL). Skipped in DEV_MODE.
    /// Migrations run before the server starts accepting requests.
    pub fn migration<F, Fut>(mut self, f: F) -> Self
    where
        F: FnOnce(PgPool) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.migrations
            .push(Box::new(move |pool| Box::pin(f(pool))));
        self
    }

    /// Wrap the auto-mounted personal access token CRUD router
    /// (`/v1/platform/auth/personal-access-tokens*`) before it is merged into the main API surface.
    ///
    /// Lets embedders apply route-specific layers — for example, a stricter rate
    /// limiter — without re-mounting the same paths and duplicating routes.
    /// The closure receives the API-key router and must return a router with
    /// the same paths.
    pub fn wrap_personal_access_token_routes<F>(mut self, wrap: F) -> Self
    where
        F: FnOnce(Router) -> Router + Send + 'static,
    {
        self.personal_access_token_routes_wrap = Some(Box::new(wrap));
        self
    }

    /// Register a pre-create policy for organization creation (EVE-607). It runs in the
    /// OSS `POST /v1/platform/orgs` handler before any row is written, sees the user and requested
    /// name, and a rejection fails creation closed with a UI-facing status/body. Lets
    /// wrappers (e.g. SaaS) gate creation on product policy (verified email, limits)
    /// without forking the handler. Unset keeps OSS behavior.
    pub fn org_create_policy(
        mut self,
        policy: Arc<dyn api::organizations::OrgCreatePolicy>,
    ) -> Self {
        self.org_create_policy = Some(policy);
        self
    }

    /// Register a post-create organization initializer (EVE-811). It runs in the OSS
    /// `POST /v1/platform/orgs` handler after built-in harnesses and the default marketplace are
    /// provisioned, so a wrapper provisions per-org resources (managed provider, budget,
    /// tenant record) in creation rather than via a reconciler. Initializers run in
    /// registration order; a required one that fails rolls the org back, an optional one
    /// only logs. None registered keeps OSS behavior.
    pub fn org_initializer(mut self, initializer: Arc<dyn org_init::OrgInitializer>) -> Self {
        self.org_initializers.push(initializer);
        self
    }

    /// Add a custom background task that runs after server initialization.
    ///
    /// The task receives a `ServerContext` with access to shared infrastructure.
    /// Tasks are spawned as tokio tasks and run concurrently.
    pub fn background_task<F, Fut>(mut self, f: F) -> Self
    where
        F: FnOnce(ServerContext) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.background_tasks
            .push(Box::new(move |ctx| Box::pin(f(ctx))));
        self
    }

    /// Build and run the server. Blocks until shutdown.
    pub async fn run(self) -> Result<()> {
        tracing::info!("everrun-api starting...");
        let host_composition = Arc::new(
            self.host_composition
                .clone()
                .unwrap_or_else(crate::platform::oss_host_composition),
        );
        // Built-in harness templates are server composition (EVE-881), threaded
        // to seeding, auth safety nets and role-based fallbacks.
        let built_in_harnesses = Arc::new(
            self.built_in_harnesses
                .clone()
                .unwrap_or_else(crate::platform::oss_built_in_harnesses),
        );
        // Connector registry and system email sender are hosted control-plane
        // services (EVE-879): composed here, not on `HostComposition`.
        let connector_registry = self
            .connector_registry
            .clone()
            .unwrap_or_else(crate::platform::oss_connector_registry);
        let email_sender = self
            .email_sender
            .clone()
            .unwrap_or_else(crate::platform::system_email_sender);
        let mut supervisor = TaskSupervisor::new();

        // =====================================================================
        // Phase 1: Storage backend & runner
        // =====================================================================
        let migrations = self.migrations;
        let crate::setup::storage_init::StorageInit {
            db,
            runner,
            background_runner,
            shared_durable_store,
            database_url,
            database_unpooled_url,
            task_broadcaster,
            actor_wakeups,
        } = crate::setup::storage_init::init_storage(&self.config, migrations).await?;

        // Background loops draw from a pool of their own (EVE-1081). Prod had
        // the durable scheduler, the observer scoring worker and the sweeps
        // around them all report `pool timed out while waiting for an open
        // connection` within two seconds of each other, on the same trace as
        // user-facing 500s, because every one of them was queued on the single
        // request pool. Handing them this backend routes their whole call graph
        // onto the reserved pool without changing a query.
        let background_db = Arc::new(db.for_background());

        // =====================================================================
        // Phase 2: Seed & infrastructure services
        // =====================================================================
        let auth_config = auth::AuthConfig::from_env();

        let encryption = match EncryptionService::from_env() {
            Ok(svc) => {
                tracing::info!("Encryption service initialized for API key storage");
                Some(Arc::new(svc))
            }
            Err(e) => {
                tracing::warn!(
                    "Encryption service not configured (SECRETS_ENCRYPTION_KEY not set): {}. API key storage disabled.",
                    e
                );
                None
            }
        };
        let slack_provisioning = crate::channels::slack::provisioning::configure(
            &mut supervisor,
            db.clone(),
            encryption.clone(),
            self.slack_app_provisioner.clone(),
        )?;
        let slack_provisioner = slack_provisioning.provisioner.clone();

        // Seed must run after encryption is resolved: single-tenant/dev seeding materializes
        // DEFAULT_*_API_KEY env vars into the default org's (encrypted) provider rows.
        supervisor.track(
            "seed",
            seed::prepare_seed_task(
                db.clone(),
                &auth_config,
                host_composition.as_ref().clone(),
                built_in_harnesses.as_ref().clone(),
                encryption.clone(),
            )
            .await?,
        );

        crate::domains::agent_channels::api_endpoint_conversion::convert_at_startup(
            &db,
            encryption.as_ref(),
        )
        .await;
        crate::platform::DbOrgEgressAllowlist::install(db.clone());
        let sqldb_store: Arc<dyn everruns_contracts::session_sqldb::SessionSqlDbStore> = Arc::new(
            crate::session_sqldb::PostgresSqlDbStore::new(db.database().clone()),
        );

        // =====================================================================
        // Phase 3: Valkey + Authentication
        // =====================================================================
        let valkey_client = crate::valkey::from_env()
            .await
            .context("Failed to initialize Valkey client")?;

        tracing::info!(
            mode = ?auth_config.mode,
            password_auth = auth_config.password_auth_enabled(),
            oauth = auth_config.oauth_enabled(),
            distributed_rate_limiting = valkey_client.is_some(),
            "Authentication configured"
        );

        // Reused later by the per-channel public-ingress rate limiters
        // (AG-UI, A2A) so distributed deployments share counters across
        // instances. Each kind gets its own `ChannelRateLimiter` keyed on a
        // distinct namespace.
        let valkey_for_channel_rate_limits = valkey_client.clone();
        // Cloned separately so API and org rate limiters can be initialized
        // before valkey_client is moved into the auth backend below.
        let valkey_for_api_rate_limits = valkey_client.clone();
        let org_rate_limiter =
            crate::auth::rate_limit::OrgRateLimiter::from_env_with_valkey(valkey_client.clone());

        let auth_backend = match self.auth_factory {
            Some(factory) => factory(db.clone(), host_composition.clone()),
            None => {
                let cfg = auth_config.clone();
                if let Some(valkey) = valkey_client {
                    Arc::new(
                        auth::BuiltinAuthBackend::with_valkey(
                            cfg,
                            db.clone(),
                            host_composition.clone(),
                            valkey,
                        )
                        .with_built_in_harnesses(built_in_harnesses.clone())
                        .with_email_sender(email_sender.clone()),
                    )
                } else {
                    Arc::new(
                        auth::BuiltinAuthBackend::new(cfg, db.clone(), host_composition.clone())
                            .with_built_in_harnesses(built_in_harnesses.clone())
                            .with_email_sender(email_sender.clone()),
                    )
                }
            }
        };
        let feature_flag_policy = crate::records::FeatureFlagPolicy::current();
        let feature_flags = feature_flag_policy.deployment_flags();
        let auth_state = auth::AuthState::new(auth_config.clone(), auth_backend.clone())
            .with_db(db.clone())
            .with_feature_flag_policy(feature_flag_policy.clone());
        tracing::info!(?feature_flags, "Feature flags computed");

        // Prometheus metrics
        let prometheus_config = api::prometheus::PrometheusConfig::from_env();
        let prometheus_handle = if prometheus_config.enabled {
            let handle = api::prometheus::install_prometheus_recorder();
            if handle.is_some() {
                let addr = prometheus_config.metrics_addr.as_deref();
                tracing::info!(addr = addr.unwrap_or("main"), "Prometheus metrics on");
            }
            handle
        } else {
            tracing::info!("Prometheus metrics disabled");
            None
        };

        // =====================================================================
        // Phase 4: Event listeners & domain/infra helpers
        // =====================================================================
        let driver_registry = Arc::new(host_composition.driver_registry().clone());
        let provider_resolver = Arc::new(
            services::ProviderResolverService::new(db.clone(), encryption.clone())
                .with_driver_registry((*driver_registry).clone()),
        );
        let listeners::Listeners {
            event_listeners,
            budget_service,
            mcp_events,
            mcp_event_triggers,
            thread_turns,
            room_posts,
            automatic_titles,
            session_sandbox_service,
            notification_service,
            observer_wake,
        } = listeners::build(
            listeners::ListenerDeps {
                db: db.clone(),
                encryption: encryption.clone(),
                host_composition: host_composition.clone(),
                auth_state: auth_state.clone(),
                auth_config: auth_config.clone(),
                provider_resolver: provider_resolver.clone(),
                observers_enabled: feature_flags.observers,
                prometheus_enabled: prometheus_handle.is_some(),
            },
            self.event_listeners,
        );

        // =====================================================================
        // Event delivery (NATS / in-memory)
        // =====================================================================
        let event_delivery = if self.config.dev_mode {
            crate::live_updates::event_delivery::EventDelivery::in_memory()
        } else {
            crate::live_updates::event_delivery::EventDelivery::from_env(db.clone()).await
        };
        let resolve_listener_database_url = || {
            database_url
                .as_deref()
                .map(|database_url| {
                    resolve_pg_listener_database_url(database_url, database_unpooled_url.as_deref())
                })
                .transpose()
        };

        // The listener feed reads on the background pool, off the requests'
        // connections; the request-path service shares it.
        let background_event_service = Arc::new(services::EventService::with_listeners(
            background_db.clone(),
            event_delivery.clone(),
            event_listeners,
        ));
        let event_service = Arc::new(background_event_service.with_database(db.clone()));
        thread_turns.bind_registry(&db, &event_service, &runner);
        automatic_titles.bind_events(&event_service);

        let sse_tracker = Arc::new(SseConnectionTracker::new(SseConnectionLimits::from_env()));

        let notification_broadcaster = if let Some(database_url) =
            resolve_listener_database_url()?.as_ref()
        {
            let flags = db.org_feature_flag_cache().clone();
            let config_rows = db.config_row_cache().clone();
            let caches = crate::live_updates::cache_invalidation::Caches { flags, config_rows };
            crate::live_updates::cache_invalidation::spawn(database_url.clone(), caches);
            let broadcaster =
                crate::live_updates::notification_notifications::NotificationNotificationBroadcaster::new(
                    database_url.clone(),
                )
                .await;
            tracing::info!("Notification broadcaster initialized for push-based SSE");
            Some(Arc::new(broadcaster))
        } else {
            tracing::info!(
                "Notification broadcaster not available (DEV_MODE), notification SSE will use polling"
            );
            None
        };

        // =====================================================================
        // Phase 5: API state construction
        // =====================================================================

        // Shared virtual mount registry — serves capability-mounted content
        // from memory without DB writes. Threaded into all file-reading paths.
        let virtual_registry = Arc::new(
            crate::domains::session_files::virtual_mount_registry::VirtualMountRegistry::new(),
        );

        let mut sessions_state = api::sessions::AppState::with_host_composition(
            db.clone(),
            runner.clone(),
            auth_state.clone(),
            host_composition.as_ref(),
            &built_in_harnesses,
            event_delivery.clone(),
        );
        let mut session_service = crate::domains::sessions::SessionService::with_registry(
            db.clone(),
            (*host_composition.capability_registry()).clone(),
        )
        .with_virtual_registry(virtual_registry.clone());
        if let Some(service) = &session_sandbox_service {
            service.bind_events(&event_service);
            session_service = session_service.with_session_sandbox_service(service.clone());
        }
        sessions_state.session_service = Arc::new(session_service);
        sessions_state.org_rate_limiter = org_rate_limiter.clone();
        let sandbox_templates_state = api::sandbox_templates::AppState::new(
            db.clone(),
            sessions_state.session_service.clone(),
            auth_state.clone(),
        )
        .with_encryption(encryption.clone());
        let session_sandbox_state = session_sandbox_service.as_ref().map(|sandbox_service| {
            api::session_sandbox::AppState::new(
                db.clone(),
                sessions_state.session_service.clone(),
                sandbox_service.clone(),
                auth_state.clone(),
            )
        });
        let messages_state = api::messages::AppState::new(
            db.clone(),
            runner.clone(),
            auth_state.clone(),
            event_delivery.clone(),
            sse_tracker.clone(),
        );
        room_posts.bind(
            messages_state.session_service.clone(),
            messages_state.message_service.clone(),
        );

        let tool_results_state = api::tool_results::AppState::new(
            db.clone(),
            runner.clone(),
            auth_state.clone(),
            event_delivery.clone(),
        );
        let events_state = api::events::AppState {
            db: db.clone(),
            session_service: Arc::new(
                crate::domains::sessions::SessionService::with_registry(
                    db.clone(),
                    (*host_composition.capability_registry()).clone(),
                )
                .with_virtual_registry(virtual_registry.clone()),
            ),
            event_service: event_service.clone(),
            sse_tracker: sse_tracker.clone(),
            auth: auth_state.clone(),
        };
        let notifications_state = api::notifications::AppState {
            db: db.clone(),
            notification_service,
            sse_tracker: sse_tracker.clone(),
            notification_broadcaster,
            auth: auth_state.clone(),
        };

        // Now that the LLM stack exists, start what grades sessions with the
        // org's models: Observers scoring and the built-in session classifiers.
        health::start_session_graders(
            &mut supervisor,
            background_db.clone(),
            crate::domains::evals::graders::Graders::for_host(
                background_db.clone(),
                &host_composition,
                driver_registry.clone(),
                provider_resolver.clone(),
            ),
            observer_wake,
            host_composition.decisions().is_configured(),
        );

        let providers_state = api::providers::AppState::new(
            db.clone(),
            encryption.clone(),
            driver_registry.clone(),
            auth_state.clone(),
            Some(provider_resolver.clone()),
        );
        let models_state = api::models::AppState::new(
            db.clone(),
            auth_state.clone(),
            Some(provider_resolver.clone()),
        );
        let voice_state = crate::channels::voice::AppState::new(
            db.clone(),
            auth_state.clone(),
            feature_flags.clone(),
            crate::channels::voice::AppDependencies {
                runner: runner.clone(),
                message_service: messages_state.message_service.clone(),
                provider_resolver: provider_resolver.clone(),
                event_delivery: event_delivery.clone(),
                encryption: encryption.clone(),
            },
            host_composition.as_ref(),
            &built_in_harnesses,
        );
        let capability_service = Arc::new(
            services::CapabilityService::with_registry(
                db.clone(),
                encryption.clone(),
                (*host_composition.capability_registry()).clone(),
            )
            .with_mcp_egress_service(host_composition.egress_service()),
        );
        let mcp_server_service = Arc::new(
            crate::domains::mcp_servers::McpServerService::with_egress_service(
                db.clone(),
                encryption.clone(),
                host_composition.egress_service(),
            ),
        );
        let command_service = Arc::new(
            crate::domains::session_commands::SessionCommandService::new(
                db.clone(),
                event_service.clone(),
                provider_resolver.clone(),
                mcp_server_service.clone(),
                (*host_composition.capability_registry()).clone(),
                driver_registry.as_ref().clone(),
                sqldb_store.clone(),
            )
            .with_encryption(encryption.clone())
            .with_virtual_registry(virtual_registry.clone()),
        );
        let plugins_state =
            api::plugins::AppState::new(db.clone(), capability_service.clone(), auth_state.clone());
        let capabilities_state = api::capabilities::AppState::new(
            db.clone(),
            capability_service.clone(),
            auth_state.clone(),
        );
        let grade_for_harnesses = everruns_core::DeploymentGrade::from_env();
        let harnesses_state = api::harnesses::AppState::new(
            db.clone(),
            capability_service.clone(),
            auth_state.clone(),
            grade_for_harnesses,
            host_composition.clone(),
        );
        let harness_examples_state = api::harness_examples::AppState {
            auth: auth_state.clone(),
            grade: grade_for_harnesses,
            host_composition: host_composition.clone(),
        };
        let commands_state = api::commands::AppState::new(
            capability_service.clone(),
            command_service,
            auth_state.clone(),
        );
        let grade = everruns_core::DeploymentGrade::from_env();
        let agent_examples_state = api::agent_examples::AppState {
            auth: auth_state.clone(),
            grade,
            host_composition: host_composition.clone(),
        };
        let agents_state = api::agents::AppState::new(
            db.clone(),
            encryption.clone(),
            capability_service.clone(),
            auth_state.clone(),
            grade,
            host_composition.clone(),
            built_in_harnesses.clone(),
        )
        .with_org_rate_limiter(org_rate_limiter.clone())
        .with_slack_provisioner(slack_provisioner.clone())
        .with_provider_services(providers_state.provider_services());
        let virtual_user_connections_state = api::virtual_user_connections::AppState::new(
            db.clone(),
            encryption.clone(),
            auth_state.clone(),
            connector_registry.clone(),
        )
        .with_hosted_web_search(self.hosted_web_search.clone());
        let eval_run_ctx = Arc::new(crate::domains::evals::runner::EvalRunContext {
            db: db.clone(),
            session_service: Arc::new(
                crate::domains::sessions::SessionService::new(db.clone())
                    .with_virtual_registry(virtual_registry.clone()),
            ),
            message_service: Arc::new(crate::domains::messages::MessageService::new(
                db.clone(),
                runner.clone(),
                event_delivery.clone(),
            )),
            // Model-backed scorers use the org's own models, as observers do.
            graders: crate::domains::evals::graders::Graders::for_host(
                db.clone(),
                &host_composition,
                driver_registry.clone(),
                provider_resolver.clone(),
            ),
            queue: Default::default(),
            fallback_harness_name: crate::domains::harnesses::record::harness_for_role(
                &built_in_harnesses,
                crate::domains::harnesses::record::BuiltInHarnessRole::Default,
            )
            .map(|h| h.name.clone()),
        });
        let evals_state = api::evals::AppState::new(db.clone(), auth_state.clone())
            .with_run_context(eval_run_ctx.clone());
        // Agent health checks are shared by HTTP and MCP (knowledge/evaluation/agent-checks.md).
        // They need a utility LLM to generate/judge cases and a default harness to host sessions.
        let utility_llm = host_composition.utility_llm_service();
        let health_check_service: Option<Arc<crate::domains::agents::AgentHealthCheckService>> =
            if utility_llm.is_configured()
                && let Some(default_harness_name) =
                    crate::domains::harnesses::record::harness_for_role(
                        &built_in_harnesses,
                        crate::domains::harnesses::record::BuiltInHarnessRole::Default,
                    )
                    .map(|h| h.name.clone())
            {
                let health_check_ctx = Arc::new(crate::domains::agents::HealthCheckRunContext {
                    db: db.clone(),
                    session_service: Arc::new(
                        crate::domains::sessions::SessionService::new(db.clone())
                            .with_virtual_registry(virtual_registry.clone()),
                    ),
                    message_service: Arc::new(crate::domains::messages::MessageService::new(
                        db.clone(),
                        runner.clone(),
                        event_delivery.clone(),
                    )),
                    utility_llm_service: utility_llm,
                    default_harness_name,
                });
                Some(Arc::new(
                    crate::domains::agents::AgentHealthCheckService::new(
                        health_check_ctx,
                        capability_service.clone(),
                    ),
                ))
            } else {
                None
            };
        let agents_state = match &health_check_service {
            Some(svc) => agents_state.with_health_check_service(svc.clone()),
            None => agents_state,
        };
        let slack_state = crate::channels::slack::events::SlackState::new(
            db.clone(),
            encryption.clone(),
            runner.clone(),
            event_delivery.clone(),
            auth_config.base_url.clone(),
        )
        .with_frontend_url(auth_config.frontend_url.clone())
        .with_decisions(&host_composition, &provider_resolver, &budget_service)
        .with_mcp_app_snapshots(commands_state.command_service.clone())
        .with_channel_host();
        let relevance = Arc::new(slack_state.relevance_checker());
        crate::channels::slack::socket_mode::spawn(&mut supervisor, slack_state.clone());
        let channel_recovery = slack_state.channels.clone();
        let channel_states = channels::ChannelStates::build(channels::ChannelDeps {
            command_service: commands_state.command_service.clone(),
            session_service: sessions_state.session_service.clone(),
            db: db.clone(),
            encryption: encryption.clone(),
            runner: runner.clone(),
            event_delivery: event_delivery.clone(),
            sse_tracker: sse_tracker.clone(),
            valkey: valkey_for_channel_rate_limits,
            auth: auth_state.clone(),
            auth_verifier: self.channel_auth_verifier.clone(),
            frontend_url: auth_config.frontend_url.clone(),
            public_chat_enabled: feature_flags.public_chat,
            mcp_event_triggers: mcp_event_triggers.clone(),
            egress: host_composition.egress_service(),
        });
        let session_files_state = api::session_files::AppState::new(
            db.clone(),
            event_service.clone(),
            auth_state.clone(),
        )
        .with_virtual_registry(virtual_registry.clone());
        let session_git_state = api::session_git::AppState::new(db.clone(), auth_state.clone());
        let session_databases_state = api::session_databases::AppState::new(
            sqldb_store.clone(),
            db.clone(),
            auth_state.clone(),
        );
        let durable_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>> =
            if let Some(ref shared_store) = shared_durable_store {
                Some(shared_store.clone() as Arc<dyn WorkflowEventStore + Send + Sync>)
            } else {
                Some(Arc::new(PostgresWorkflowEventStore::new(db.pool().clone()))
                    as Arc<dyn WorkflowEventStore + Send + Sync>)
            };
        // TM-DURABLE-010: All durable endpoints require admin role
        let durable_state = api::durable::AppState::new(
            durable_store.clone(),
            auth_state.clone(),
            task_broadcaster.clone(),
            event_delivery.backend_name().to_string(),
        )
        .with_event_delivery(event_delivery.clone());
        durable_state.spawn_metrics_sampler();
        // Bridge durable MetricsCollector gauges to Prometheus
        if prometheus_handle.is_some() {
            api::prometheus::spawn_gauge_bridge(durable_state.metrics_collector().clone());
            api::prometheus::spawn_storage_pool_gauge_bridge(&db);
        }
        let scheduler_store = durable_store.clone();
        // The durable scheduler's own store runs on the background pool
        // (EVE-1081). `claim_due_schedules` is the loop that Sentry
        // EVERRUNS-15/16 caught timing out; the request-path copies above keep
        // the request pool. Dev mode has no pools, so it shares the store.
        let background_scheduler_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>> =
            if shared_durable_store.is_some() {
                durable_store.clone()
            } else {
                Some(Arc::new(PostgresWorkflowEventStore::new(
                    db.background_pool().clone(),
                ))
                    as Arc<dyn WorkflowEventStore + Send + Sync>)
            };
        let rooms_state = api::rooms::AppState {
            db: db.clone(),
            encryption: encryption.clone(),
            capability_service: capability_service.clone(),
            auth: auth_state.clone(),
            session_service: messages_state.session_service.clone(),
            message_service: messages_state.message_service.clone(),
            relevance: Some(relevance.clone()),
        };
        {
            let db = db.clone();
            let sessions = messages_state.session_service.clone();
            let messages = messages_state.message_service.clone();
            let relevance = rooms_state.relevance.clone().map(|checker| {
                crate::domains::rooms::wake::RelevanceRun {
                    checker,
                    sessions: sessions.clone(),
                    messages: messages.clone(),
                }
            });
            supervisor.spawn(
                "application_room_dispatch",
                crate::background::supervised_task::RestartPolicy::always_after(
                    std::time::Duration::from_secs(1),
                ),
                move || {
                    let (db, sessions, messages, relevance) = (db.clone(), sessions.clone(), messages.clone(), relevance.clone());
                    async move {
                        loop {
                            for _ in 0..20 {
                                match crate::domains::rooms::dispatch::tick_with_relevance(&db, &sessions, &messages, relevance.clone()).await {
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
        let mut agent_triggers_state = api::agent_triggers::AppState::new(
            db.clone(),
            encryption.clone(),
            scheduler_store.clone(),
            capability_service.clone(),
            auth_state.clone(),
            messages_state.session_service.clone(),
            messages_state.message_service.clone(),
        )
        .with_mcp_event_triggers(mcp_event_triggers.clone())
        .with_channels(channel_recovery.clone());
        agent_triggers_state.external_egress = Some(host_composition.egress_service());
        agent_triggers_state.connection_resolver = optional_connection_resolver(
            &db,
            &encryption,
            &auth_config,
            host_composition.egress_service(),
        );
        let schedules_state = api::schedules::routes(
            api::schedules::ScheduleAppState::new(
                db.clone(),
                durable_store.clone(),
                auth_state.clone(),
            )
            .with_org_rate_limiter(org_rate_limiter.clone()),
        );
        let mut organizations_state = api::organizations::AppState::with_harnesses(
            db.clone(),
            auth_state.clone(),
            built_in_harnesses.as_ref().clone(),
        );
        organizations_state.org_rate_limiter = org_rate_limiter.clone();
        organizations_state.org_create_policy = self.org_create_policy;
        organizations_state.org_initializers = self.org_initializers;
        let default_plane = crate::domains::data_plane::default_plane::initializer();
        organizations_state.org_initializers.extend(default_plane);
        let org_invitations_state = api::org_invitations::AppState::new(
            db.clone(),
            auth_state.clone(),
            email_sender.clone(),
            auth_config.frontend_url.clone(),
        );
        let workspace_files_state =
            api::workspace_files::AppState::new(db.clone(), auth_state.clone())
                .with_virtual_registry(virtual_registry.clone());
        let user_connections_state = api::user_connections::AppState::new(
            db.clone(),
            encryption.clone(),
            auth_state.clone(),
            auth_config.clone(),
            connector_registry.clone(),
            mcp_server_service,
        );
        let background_session_schedule_service = Arc::new(
            crate::domains::session_schedules::SessionScheduleService::new(background_db.clone()),
        );
        let session_schedules_state =
            api::session_schedules::AppState::new(db.clone(), auth_state.clone());
        let session_tasks_state = api::session_tasks::AppState::new(
            db.clone(),
            auth_state.clone(),
            event_service.clone(),
        );

        // MCP endpoint: derive the protected-resource metadata URL from
        // auth_config.base_url. Path-derived per RFC 9728 §3.1 for resource
        // `{root}/mcp` → `{root}/.well-known/oauth-protected-resource/mcp`.
        let mcp_root_url = auth::builtin::root_url_from_api_base(&auth_config.base_url);
        let mcp_resource_metadata_url =
            format!("{mcp_root_url}/.well-known/oauth-protected-resource/mcp");
        // Canonical MCP resource (`{root}/mcp`) that MCP OAuth tokens are bound
        // to (RFC 8707). Must match the `aud` minted in `mcp_oauth.rs` so the
        // audience check in `validate_mcp_token` accepts real MCP tokens (TM-MCP-006).
        let mcp_resource = format!("{mcp_root_url}/mcp");
        let provider_services = providers_state.provider_services();
        let mcp_endpoint_state = api::mcp_endpoint::AppState::new(
            db.clone(),
            runner.clone(),
            auth_state.clone(),
            host_composition.as_ref(),
            &built_in_harnesses,
            event_service.clone(),
            encryption.clone(),
            scheduler_store.clone(),
            capability_service.clone(),
            Some(sqldb_store.clone()),
        )
        .with_connector_registry(connector_registry.clone())
        .with_org_rate_limiter(org_rate_limiter.clone())
        .with_virtual_registry(virtual_registry.clone())
        .with_resource_metadata_url(mcp_resource_metadata_url)
        .with_mcp_resource(mcp_resource)
        // URL mode elicitation pages hang off the same root `/mcp` is served
        // under, so a client that can reach the endpoint can reach the page.
        .with_elicitation_base_url(mcp_root_url.clone())
        .with_mcp_events(mcp_events)
        .with_relevance(relevance.clone())
        .with_slack_provisioner(slack_provisioner.clone())
        .with_channels(channel_recovery.clone())
        .with_mcp_oauth_checker(Some(api::user_connections::OAuthConnectionChecker::shared(
            user_connections_state.clone(),
        )))
        .with_provider_services(provider_services.clone())
        .with_system_doctor(health::system_doctor(
            &db,
            &scheduler_store,
            &encryption,
            &auth_config,
            &host_composition,
        ))
        .with_connection_resolver(optional_connection_resolver(
            &db,
            &encryption,
            &auth_config,
            host_composition.egress_service(),
        ));
        let mcp_endpoint_state = match &session_sandbox_service {
            Some(service) => mcp_endpoint_state.with_session_sandbox_service(service.clone()),
            None => mcp_endpoint_state,
        };
        let mcp_endpoint_state = match &health_check_service {
            Some(svc) => mcp_endpoint_state.with_health_check_service(svc.clone()),
            None => mcp_endpoint_state,
        };
        let api_state = api::state::ApiState::from_mcp(&mcp_endpoint_state);
        let (application_state, published_mcp_state) = channels::publication_states(
            &channel_states,
            rooms_state.clone(),
            auth_state.clone(),
            self.channel_auth_verifier.clone(),
        );
        let (channel_api_routes, channel_root_routes) = channel_states.into_routes(&api_state);
        let agent_source_ctx = api::mcp_endpoint::domain_context(
            everruns_core::Caller::internal(0),
            &mcp_endpoint_state,
        );

        let health_state = health::HealthState::new(&auth_config, &db, &event_delivery);

        let feature_flags_state = api::feature_flags::AppState {
            flags: feature_flags.clone(),
        };

        // Agent discovery: MCP server card + auth.md, both derived from the
        // live auth config so a self-hosted deployment describes itself.
        let agent_discovery_state = api::agent_discovery::AppState::for_deployment(
            mcp_root_url.clone(),
            auth_config.base_url.clone(),
            auth_config.mode.clone(),
        );
        let http_signing_keys_state = api::http_signing_keys::AppState::from_env();

        http_layers::log_configuration(&self.config);
        // Phase 6: Build API router.
        let mut api_routes = Router::new()
            .merge(api::agent_examples::routes(agent_examples_state))
            .merge(api::agents::routes(agents_state))
            .merge(api::agent_credentials::routes(api_state.clone()))
            .merge(api::credentials::routes(api_state.clone()))
            .merge(api::github_apps::agent_routes(api_state.clone()))
            .merge(api::runtime_auth::routes(api::runtime_auth::AppState {
                db: db.clone(),
                auth: auth_state.clone(),
                encryption: encryption.clone(),
                verifier: self.channel_auth_verifier.clone().unwrap_or_default(),
            }))
            .merge(api::virtual_users::routes(api_state.clone()))
            .merge(api::organization_connections::routes(
                virtual_user_connections_state.clone(),
            ))
            .merge(api::virtual_user_connections::routes(
                virtual_user_connections_state,
            ))
            .merge(api::agent_channels::routes(agent_triggers_state.clone()))
            .merge(api::external_agents::routes(agent_triggers_state.clone()))
            .merge(api::agent_triggers::routes(agent_triggers_state))
            // Evals routes are conditionally merged below based on feature flag.
            .merge(api::harness_examples::routes(harness_examples_state))
            .merge(api::harnesses::routes(harnesses_state))
            .merge(api::sessions::routes(sessions_state))
            .merge(api::applications::routes(application_state))
            .merge(api::rooms::routes(rooms_state))
            .merge(api::messages::routes(messages_state))
            .merge(crate::channels::voice::routes(voice_state))
            .merge(api::tool_results::routes(tool_results_state))
            .merge(api::events::routes(events_state))
            .merge(api::models::routes(models_state))
            .merge(api::providers::routes(providers_state))
            .merge(api::mcp_servers::routes(api_state.clone()))
            .merge(api::model_presets::routes(api_state.clone()))
            .merge(api::plugins::routes(plugins_state))
            .merge(api::capabilities::routes(capabilities_state))
            .merge(api::session_files::routes(session_files_state))
            .merge(api::session_git::routes(session_git_state))
            .merge(api::session_resources::routes(api_state.clone()))
            .merge(api::session_tasks::routes(session_tasks_state))
            .merge(api::session_storage::routes(api_state.clone()))
            .merge(api::session_databases::routes(session_databases_state))
            .merge(api::users::routes(api_state.clone()))
            .merge(api::resolver::routes(api_state.clone()))
            .merge(api::durable::routes(durable_state))
            .merge(api::monitoring::routes(api::monitoring::AppState::new(
                db.clone(),
                auth_state.clone(),
            )))
            .merge(schedules_state)
            .merge(api::files::routes(api_state.clone()))
            .merge(api::images::routes(api_state.clone()))
            .merge(api::extractions::routes(api_state.clone()))
            .merge(api::skills::routes(api_state.clone()))
            .merge(api::organizations::routes(organizations_state))
            .merge(api::org_invitations::routes(org_invitations_state))
            .merge(api::task_webhooks::routes(api_state.clone()))
            .merge(api::org_feature_flags::routes(
                api::org_feature_flags::AppState::new(
                    db.clone(),
                    auth_state.clone(),
                    feature_flag_policy.clone(),
                ),
            ))
            .merge(api::health_issues::routes(api_state.clone()))
            .merge(api::tracing_destinations::routes(api_state.clone()))
            .merge(api::system::routes(api_state.clone()))
            .merge(api::memory::routes(api_state.clone()))
            .merge(api::workspaces::routes(api_state.clone()))
            .merge(api::workspace_files::routes(workspace_files_state))
            .merge(api::memory_files::routes(api_state.clone()))
            .merge(api::knowledge::routes(api_state.clone()))
            .merge(api::user_connections::routes(user_connections_state))
            .merge(api::user_preferences::routes(api_state.clone()))
            .merge(api::session_schedules::routes(session_schedules_state))
            .merge(api::audit_logs::routes(api_state.clone()))
            .merge(api::session_trace::routes(api_state.clone()))
            .merge(api::commands::routes(commands_state))
            .merge(api::command_dispatch::routes(mcp_endpoint_state.clone()))
            .merge(crate::channels::slack::events::routes(slack_state.clone()))
            .merge(crate::channels::slack::install::routes(
                crate::channels::slack::install::SlackInstallState::new(
                    slack_state,
                    auth_state.clone(),
                    auth_config.frontend_url.clone(),
                    slack_provisioning,
                ),
            ))
            .merge(channel_api_routes)
            .merge(api::feature_flags::routes(feature_flags_state))
            .merge(api::budgets::routes(api::budgets::AppState::new(
                db.clone(),
                budget_service.clone(),
                auth_state.clone(),
            )));

        api_routes = api_routes.merge(api::notifications::routes(notifications_state));

        if feature_flags.evals {
            api_routes = api_routes.merge(api::evals::routes(evals_state));
        } else {
            tracing::info!("Evals disabled via feature flag");
        }

        if feature_flags.observers {
            api_routes = api_routes.merge(api::observers::routes(api_state.clone()));
        } else {
            tracing::info!("Observers disabled via feature flag");
        }

        // Every Session can resolve a primary Sandbox, including one with no compute.
        // This is a core resource now that new Sessions pin specifications; only the
        // optional provider adapters remain deployment-gated.
        api_routes = api_routes.merge(api::sandbox_templates::routes(sandbox_templates_state));
        if let Some(session_sandbox_state) = session_sandbox_state {
            api_routes = api_routes.merge(api::session_sandbox::routes(session_sandbox_state));
        }

        // Personal access token CRUD — auth-provider-agnostic, always mounted.
        // Embedders can wrap this router via `wrap_personal_access_token_routes()` to attach
        // route-specific middleware (e.g. stricter rate limits) without
        // re-mounting and duplicating the paths.
        let pat_router =
            crate::auth::personal_access_token_routes(crate::auth::PersonalAccessTokenState {
                db: db.clone(),
                auth: auth_state.clone(),
                resource_limits: crate::server::ResourceLimitsConfig::from_env(),
            });
        let pat_router = apply_personal_access_token_routes_wrap(
            self.personal_access_token_routes_wrap,
            pat_router,
        );
        api_routes = api_routes.merge(pat_router);

        // Auth-specific routes (login, register, OAuth — provider-dependent)
        if let Some(auth_routes) = auth_backend.auth_routes() {
            api_routes = api_routes.merge(auth_routes);
        }

        // Extra routes (SaaS billing, custom endpoints, etc.)
        for routes in self.extra_routes {
            api_routes = api_routes.merge(routes);
        }

        let (app_router, api_routes, api_rate_limiter) = http_layers::api_routers(
            api_routes,
            &auth_state.config,
            &self.config.api_prefix,
            &self.pat_route_classes,
            valkey_for_api_rate_limits,
        );

        // MCP stays mounted; per-request auth, org policy and root rate limits
        // enforce access (TM-MCP-001, TM-MCP-006). Elicitation pages use browser
        // cookie auth through AuthUser rather than MCP credentials.
        let mcp_elicitation_state = api::mcp_elicitation::AppState::new(
            db.clone(),
            encryption.clone(),
            auth_state.clone(),
            auth_config.base_url.clone(),
        );
        let mut root_routes =
            channels::mcp_routes(mcp_endpoint_state, published_mcp_state, app_router)
                .merge(api::mcp_elicitation::routes(mcp_elicitation_state))
                .merge(channel_root_routes);

        if let Some(public_routes) = auth_backend.public_routes() {
            root_routes = root_routes.merge(public_routes);
        }

        // TM-DOS: Apply the same per-IP rate limiting to root routes (MCP, OAuth)
        // as to API routes, to prevent brute-force and DoS on unthrottled endpoints.
        let root_routes = http_layers::rate_limit(root_routes, api_rate_limiter.as_ref());

        // Main router
        let mut app = Router::new()
            .merge(health::routes(health_state))
            .route(
                "/api-doc/openapi.json",
                get(|| async { Json(ApiDoc::openapi()) }),
            )
            .merge(api::agent_discovery::routes(agent_discovery_state))
            .merge(api::http_signing_keys::routes(http_signing_keys_state))
            .merge(root_routes)
            .merge(build_router_with_prefix(
                api_routes,
                &self.config.api_prefix,
            ));

        // Mount /metrics endpoint:
        //  - METRICS_ADDR set → dedicated internal-only server (recommended)
        //  - METRICS_ADDR unset + METRICS_PUBLIC_ON_MAIN=true → main router (dev/local)
        //  - otherwise → do not expose /metrics HTTP endpoint
        if let Some(ref handle) = prometheus_handle {
            if let Some(ref addr) = prometheus_config.metrics_addr {
                supervisor.track(
                    "prometheus_metrics_server",
                    api::prometheus::spawn_metrics_server(handle.clone(), addr.clone()),
                );
            } else if prometheus_config.public_on_main {
                app = app.merge(api::prometheus::route(handle.clone()));
            } else {
                tracing::info!(
                    "Prometheus metrics HTTP endpoint not exposed on main API server; set METRICS_ADDR or METRICS_PUBLIC_ON_MAIN=true"
                );
            }
        }

        let app = http_layers::apply_outer_layers(
            app,
            &self.config.cors_origins,
            api::agent_api_cors::ApiChannelOrigins::new(db.clone(), encryption.clone()),
            &feature_flags,
            prometheus_handle.is_some(),
        );
        // Rewrite before the real router and its layers so MatchedPath,
        // metrics, permissions and throttles all see the canonical route.
        let app = crate::server::with_platform_api_compatibility(
            app,
            &self.config.api_prefix,
            &self.pat_route_classes,
            self.legacy_api_paths,
        );

        // =====================================================================
        // Phase 7: Background tasks
        // =====================================================================
        let error_reporter: SharedErrorReporter = self
            .error_reporter
            .clone()
            .unwrap_or_else(|| Arc::new(NoopErrorReporter));
        if self.error_reporter.is_some() {
            tracing::info!("Embedder error reporter installed");
        }

        let server_context = ServerContext {
            db: db.clone(),
            event_service: event_service.clone(),
            event_delivery: event_delivery.clone(),
            encryption: encryption.clone(),
            runner: runner.clone(),
            driver_registry: driver_registry.clone(),
            host_composition: host_composition.clone(),
            email_sender: email_sender.clone(),
            egress_service: host_composition.egress_service(),
            utility_llm_service: host_composition.utility_llm_service(),
            error_reporter: error_reporter.clone(),
        };

        background::spawn_custom_worker_server(&mut supervisor, db.clone(), event_service.clone())?;
        background::spawn_external_workers(
            &mut supervisor,
            db.clone(),
            event_service.clone(),
            encryption.clone(),
            host_composition.egress_service(),
        )?;

        let worker_link = background::WorkerLinkDeps {
            db: db.clone(),
            encryption: encryption.clone(),
            event_service: event_service.clone(),
            runner: runner.clone(),
            host_composition: host_composition.clone(),
            connector_registry: connector_registry.clone(),
            provider_resolver: provider_resolver.clone(),
            provider_services,
            permission_resolver: auth_state.permission_resolver.clone(),
            sqldb_store: sqldb_store.clone(),
            org_rate_limiter: org_rate_limiter.clone(),
            virtual_registry: virtual_registry.clone(),
            slack_provisioner: slack_provisioner.clone(),
            channels: channel_recovery.clone(),
        };
        if !self.config.dev_mode {
            background::spawn_grpc_server(
                &mut supervisor,
                &self.config.grpc_addr,
                worker_link,
                task_broadcaster.clone(),
            )?;

            // -- Stale task reclamation (everruns_durable::maintenance) --
            crate::background::durable_reaper::spawn_stale_task_reaper(
                &mut supervisor,
                db.pool().clone(),
                Arc::new(crate::background::durable_reaper::ReapErrorReporter::new(
                    error_reporter.clone(),
                )),
            );

            background::spawn_engine_agent_publisher(
                &mut supervisor,
                db.clone(),
                encryption.clone(),
            );
            background::spawn_model_sync(
                &mut supervisor,
                db.clone(),
                driver_registry.clone(),
                encryption.clone(),
            );
        } else if let Some(shared_store) = shared_durable_store {
            background::spawn_dev_task_worker(
                &mut supervisor,
                shared_store,
                worker_link,
                background::DevWorkerExtras {
                    budget_service: budget_service.clone(),
                    durable_store: durable_store.clone(),
                    connection_resolver: optional_connection_resolver(
                        &db,
                        &encryption,
                        &auth_config,
                        host_composition.egress_service(),
                    ),
                    actor_wakeups,
                },
            );
        } else {
            tracing::info!("DEV MODE: gRPC server disabled, no task worker available");
        }

        // Channel deliveries a restart cut off resume here. Slack's host
        // resolves every channel type, so one loop covers them all.
        if let Some(channels) = channel_recovery {
            supervisor.track(
                "email_intake",
                crate::channels::email::worker::Worker {
                    db: Arc::new(db.for_background()),
                    encryption: encryption.clone(),
                    channels: channels.clone(),
                    decisions: relevance.clone(),
                }
                .spawn(),
            );
            supervisor.track(
                "channel_delivery_recovery",
                channels
                    .host
                    .spawn_recovery(std::time::Duration::from_secs(30)),
            );
        }

        // Eval cases run as durable tasks on this replica's eval pool.
        if let Some(store) = background_scheduler_store.clone() {
            let pool = crate::domains::evals::start_case_pool(store, eval_run_ctx).await;
            supervisor.track_optional("eval_cases", pool);
        }
        // -- Durable task scheduler (both prod and dev) --
        let cluster_jobs_store = background_scheduler_store.clone();
        if let Some(store) = background_scheduler_store {
            crate::background::system_schedules::ensure_worker_schedules(&store).await;
            let scheduler = everruns_durable::DurableScheduler::with_defaults(
                store,
                format!("scheduler-{}", uuid::Uuid::now_v7()),
            );
            let _scheduler_shutdown = scheduler.spawn();
            tracing::info!("Durable task scheduler started");
        }

        health::start(&mut supervisor, background_db.clone(), encryption.clone()).await;

        // MCP event trigger subscriptions are renewed before their refreshBefore.
        supervisor.track(
            "mcp_event_trigger_refresher",
            mcp_event_triggers.spawn_refresher(),
        );
        background::start_maintenance(
            &mut supervisor,
            background::MaintenanceDeps {
                agent_source_ctx,
                encryption: encryption.clone(),
                background_db: background_db.clone(),
                background_pool: db.background_pool().clone(),
                background_runner,
                background_event_service,
                background_session_schedule_service,
                event_delivery: event_delivery.clone(),
                // GitHub connection resolver for the Memory and knowledge index source syncs.
                connection_resolver: optional_connection_resolver(
                    &db,
                    &encryption,
                    &auth_config,
                    host_composition.egress_service(),
                ),
                driver_registry: driver_registry.clone(),
                session_sandbox_service: session_sandbox_service.clone(),
                egress: host_composition.egress_service(),
            },
            cluster_jobs_store,
        )
        .await;
        // -- Custom background tasks --
        spawn_background_tasks(&mut supervisor, &server_context, self.background_tasks);

        // =====================================================================
        // Phase 8: Start HTTP server
        // =====================================================================
        serve::serve(&self.config.addr, app).await
    }
}

#[cfg(test)]
mod tests;
