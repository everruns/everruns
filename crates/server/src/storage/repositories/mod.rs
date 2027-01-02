// Repository layer for database operations
// Decision: PostgreSQL-backed, split into per-entity modules (EVE-100). An
// entity's rows sit beside its repository in `<entity>/rows.rs` and are
// re-exported here, so callers name them as `crate::storage::*`.

mod agent_activity;
pub use sessions::agent_breakdown::{
    AgentBreakdownDayRow, AgentBreakdownGroupRow, AgentBreakdownNameRow, AgentBreakdownScope,
    AgentHandoffCountsRow,
};
pub use sessions::failures::{AgentFailureTotals, FailedSessionRow};
mod agent_channels;
pub use agent_channels::conversion::{
    ApiEndpointChannelRow, ConvertedApiChannelRow, LockedApiEndpointChannel,
};
pub use agent_channels::rows::*;
mod agent_check_rules;
pub use agent_check_rules::rows::*;
mod agent_health_checks;
pub use agent_health_checks::rows::*;
mod agent_keys;
pub use agent_keys::rows::*;
mod credential_bindings;
pub use credential_bindings::rows::*;
mod agent_scripts;
pub use agent_scripts::rows::*;
mod agent_triggers;
pub use agent_triggers::rows::*;
mod agent_package_setups;
mod agent_sources;
pub use agent_sources::AgentSourceRow;
mod application_collaboration;
mod applications;
pub use application_collaboration::*;
pub use applications::ApplicationRow;
mod agents;
pub use agents::rows::*;
mod audit_logs;
pub use audit_logs::rows::*;
mod auth;
pub use auth::rows::*;
mod budgets;
pub use budgets::rows::*;
mod model_presets;
pub use model_presets::rows::*;
mod compaction_checkpoints;
pub use compaction_checkpoints::rows::*;
mod actor_connections;
pub use actor_connections::github_everruns_app::EverrunsAppOrgLink;
pub use actor_connections::rows::*;
mod actors;
pub use actor_connections::OrganizationConnectionInUse;
pub use actors::rows::*;
pub use advisory_locks::ADVISORY_LOCK_WAIT;
pub use agent_activity::{
    AGENT_ACTIVITY_HOURS, AgentActivityRows, AgentLoadRow, AgentRunBucketRow,
    AgentTriggerSummaryRow, CHANNEL_ACTIVITY_DAYS, ChannelAudienceRow, ChannelSessionBucketRow,
};
pub use budgets::BudgetSubjectLookup;
mod a2a_push_configs;
mod advisory_locks;
mod channel_host;
pub mod pool_sizing;
pub use channel_host::{
    ChannelInputTargetRow, ChannelPendingDeliveryRow, MAX_RECOVERY_AGE, MAX_RECOVERY_ATTEMPTS,
    WorkChatShareEventRow,
};
mod agent_avatars;
mod agent_helper_connections;
mod agent_trigger_mcp_subscriptions;
mod command_idempotency;
mod declarative_capabilities;
pub use declarative_capabilities::rows::*;
mod data_plane_credentials;
pub use data_plane_credentials::DpLinkCredentialsRow;
mod data_plane_input_provenance;
mod data_plane_runtime;
pub use data_plane_runtime::RuntimeRefresh;
mod data_plane_feed_core;
mod data_plane_feed_inbox;
mod data_plane_mutable;
mod data_plane_stream;
pub use data_plane_feed_inbox::{DpFeedInboxClaim, DpFeedInboxRecord};
mod data_plane;
pub use data_plane::*;
mod data_plane_moves;
mod data_plane_review;
pub use data_plane_moves::*;
mod engine_agents;
mod engine_sessions;
pub use engine_agents::{EngineAgentKeyRow, EngineAgentPublishRow};
pub use engine_sessions::EngineBindingRow;
mod entity_changes;
mod evals;
pub use evals::rows::*;
mod events;
pub use events::ActorLeaseFenceRejected;
pub(crate) use events::feed;
pub use events::rows::*;
mod files;
mod llm_request_packs;
mod llm_request_parts;
pub use files::rows::*;
pub use llm_request_packs::PromptRepack;
pub use llm_request_parts::PromptMoveBatch;
mod github_apps;
pub use github_apps::rows::*;
mod harnesses;
pub use harnesses::rows::*;
mod health_issues;
mod knowledge_bases;
pub use knowledge_bases::rows::*;
mod knowledge_indexes;
pub use knowledge_indexes::rows::*;
mod manager_context;
mod mcp_event_subscriptions;
mod mcp_servers;
pub use mcp_servers::rows::*;
mod mcp_tool_labels;
pub use mcp_tool_labels::rows::*;
mod message_feedback;
mod message_reactions;
pub use message_feedback::rows::*;
pub use message_reactions::{ReactedMessageRow, ReactionEventRow};
mod memory;
pub use memory::rows::*;
mod monitoring;
mod notifications;
pub use monitoring::*;
pub use notifications::rows::*;
mod oauth_grants;
mod rooms;
pub use oauth_grants::rows::*;
pub use oauth_grants::{
    CreateOrgIdentityProvider, IDENTITY_PROVIDER_ACCESS, OAUTH_GRANT_ACCESS_READ_AND_RUN,
    OAUTH_GRANT_ACCESS_READ_ONLY, ORG_MCP_CLIENT_MODES,
};
pub use rooms::memory::*;
pub use rooms::rows::*;
mod observers;
pub use observers::rows::*;
mod org_feature_flags;
mod org_slack_connections;
mod organizations;
pub use organizations::rows::*;
mod plugins;
pub use plugins::rows::*;
mod principals;
pub use principals::rows::*;
mod providers;
pub use providers::rows::*;
mod schedules;
pub use schedules::rows::*;
mod session_actors;
pub use session_actors::rows::*;
pub use session_actors::{
    DEFAULT_ACTOR_LEASES_PER_ORG, ENGINE_HOSTING_FLAG, MAX_ACTOR_LEASE_BATCH,
    MAX_ACTOR_RENEWAL_BATCH, mark_session_actor_resumable, mark_session_actor_runnable,
    sticky_grace,
};
mod session_databases;
pub use session_databases::{CreateSessionDatabase, SessionDatabaseRow};
mod session_delete;
mod session_files;
pub use session_files::rows::*;
mod session_git;
pub use session_git::rows::*;
mod session_participants;
pub use session_participants::rows::*;
mod session_resources;
pub use session_resources::rows::*;
mod session_storage;
pub use session_storage::rows::*;
mod session_tasks;
pub use session_tasks::rows::*;
mod sessions;
pub use sessions::rows::*;
mod session_trace;
pub use session_trace::reads::*;
pub use session_trace::rows::*;
pub use session_trace::{
    TRACE_PASS_BUDGET, from_events as session_trace_from_events,
    projection as session_trace_projection,
};
mod skills;
pub use skills::rows::*;
mod user_connections;
pub use user_connections::rows::*;
mod user_mcp_servers;
mod user_preferences;
pub use user_mcp_servers::{
    CatalogListing, OwnedMcpServerRow, UserMcpServerRow, free_user_server_name,
};
pub use user_preferences::rows::*;
mod users;
pub use users::rows::*;
mod actor_preferences;
mod waiting_turn_resolutions;
mod workspaces;
pub use workspaces::rows::*;

#[cfg(test)]
mod tests;

use anyhow::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::config::{env_duration_secs, env_or};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Database pool configuration loaded from environment variables.
///
/// Two pools, not one (EVE-1081). The request pool is sized for HTTP handlers
/// and uses a shorter bounded acquire timeout, because a caller is waiting on
/// the other end of every acquire. The background pool is small and patient,
/// because nobody is waiting on a sweep and the next tick would only retry into
/// the same contention. Sharing one pool made saturation from any source fail
/// every consumer at the same instant; see `Database::connect_with_config`.
pub struct DatabasePoolConfig {
    pub max_connections: u32,
    pub min_connections: u32,
    pub acquire_timeout: std::time::Duration,
    pub idle_timeout: std::time::Duration,
    /// Connections reserved for background sweeps. Sized against the number of
    /// background loops the server spawns (currently ~10), each of which runs
    /// its queries sequentially.
    /// Brief queuing among sweeps is fine — that contention is bounded and
    /// self-inflicted, which is exactly what sharing with the request path was
    /// not. `0` puts background work back on the request pool — the
    /// pre-EVE-1081 behavior, kept as a config-only rollback.
    pub background_max_connections: u32,
    /// Acquire timeout for the background pool. Deliberately far longer than
    /// the request timeout: a sweep can afford to wait.
    pub background_acquire_timeout: std::time::Duration,
    /// Connections reserved for actor lease renewals, the writes that keep a
    /// running turn alive. Separate from the request pool so a burst of API
    /// reads cannot hold a renewal past the lease TTL: production ran with a
    /// two-connection request pool, renewals queued 20-30 s behind console
    /// and synthetic-check reads, every lease of a long run expired and the
    /// turn was sealed as one that "keeps failing without progress".
    /// A worker renews all its leases in one statement per tick, so one
    /// connection serves every worker of a server. `0` renews on the request
    /// pool again (config-only rollback).
    pub liveness_max_connections: u32,
}

impl Default for DatabasePoolConfig {
    fn default() -> Self {
        Self {
            max_connections: 50,
            min_connections: 5,
            acquire_timeout: std::time::Duration::from_secs(5),
            idle_timeout: std::time::Duration::from_secs(300),
            background_max_connections: 8,
            background_acquire_timeout: std::time::Duration::from_secs(30),
            liveness_max_connections: 1,
        }
    }
}

impl DatabasePoolConfig {
    /// Load pool configuration from environment variables with sensible defaults.
    pub fn from_env() -> Self {
        let defaults = Self::default();
        Self {
            max_connections: env_or("DATABASE_POOL_MAX", defaults.max_connections),
            min_connections: env_or("DATABASE_POOL_MIN", defaults.min_connections),
            acquire_timeout: env_duration_secs(
                "DATABASE_ACQUIRE_TIMEOUT_SECS",
                defaults.acquire_timeout,
            ),
            idle_timeout: env_duration_secs("DATABASE_IDLE_TIMEOUT_SECS", defaults.idle_timeout),
            background_max_connections: env_or(
                "DATABASE_BACKGROUND_POOL_MAX",
                defaults.background_max_connections,
            ),
            background_acquire_timeout: env_duration_secs(
                "DATABASE_BACKGROUND_ACQUIRE_TIMEOUT_SECS",
                defaults.background_acquire_timeout,
            ),
            liveness_max_connections: env_or(
                "DATABASE_LIVENESS_POOL_MAX",
                defaults.liveness_max_connections,
            ),
        }
    }

    /// Connections this process opens to PostgreSQL across all pools.
    pub fn total_max_connections(&self) -> u32 {
        self.max_connections
            .saturating_add(self.background_max_connections)
            .saturating_add(self.liveness_max_connections)
    }
}

/// Max search tokens to prevent oversized queries from long inputs (e.g. a poem).
const MAX_SEARCH_TOKENS: usize = 8;

/// Escape SQL LIKE special characters (`%`, `_`, `\`) so user input is treated
/// as literal text.
fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' | '_' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Build multi-word search SQL conditions. Each whitespace-separated token must
/// match somewhere in the concatenated fields (case-insensitive).
///
/// Returns `(sql_fragment, patterns)` where `sql_fragment` looks like
/// ` AND (lower_expr LIKE $2 ESCAPE '\') AND (lower_expr LIKE $3 ESCAPE '\')`
/// and `patterns` is `["%token1%", "%token2%"]`.
///
/// `lower_expr` should be a SQL expression like
/// `LOWER(name || ' ' || COALESCE(description, ''))`.
///
/// Tokens are capped at [`MAX_SEARCH_TOKENS`] to prevent performance
/// degradation from excessively long queries.
fn build_search_sql(
    search: Option<&str>,
    lower_expr: &str,
    start_param: usize,
) -> (String, Vec<String>) {
    let tokens: Vec<String> = search
        .filter(|q| !q.trim().is_empty())
        .map(|q| {
            q.trim()
                .to_lowercase()
                .split_whitespace()
                .take(MAX_SEARCH_TOKENS)
                .map(|t| format!("%{}%", escape_like(t)))
                .collect()
        })
        .unwrap_or_default();

    if tokens.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut sql = String::new();
    for (i, _) in tokens.iter().enumerate() {
        use std::fmt::Write;
        write!(
            sql,
            " AND ({lower_expr} LIKE ${idx} ESCAPE '\\')",
            idx = start_param + i
        )
        .unwrap();
    }
    (sql, tokens)
}

#[derive(Clone)]
pub struct Database {
    /// The request pool. Queries on it join the current task's command
    /// transaction when one is open (`crate::storage::transaction`).
    pool: crate::storage::transaction::TxPool,
    /// Connections reserved for background sweeps (EVE-1081). Separate from
    /// `pool` so a request burst cannot starve them; equal to `pool` when the
    /// database was built without a background pool (tests, embedded uses).
    background_pool: PgPool,
    /// Connections reserved for actor lease renewals
    /// (`DatabasePoolConfig::liveness_max_connections`); equal to the request
    /// pool when the database was built without one.
    liveness_pool: PgPool,
    /// Optional S3-compatible blob backend. When set, file/image content bytes
    /// are offloaded to the object store and these tables hold only metadata +
    /// a pointer. `None` keeps bytes inline in
    /// PostgreSQL (default behavior).
    blob_store: Option<crate::storage::blob_store::SharedBlobStore>,
    /// Keeps a test's private database alive while any clone uses it.
    test_database: Option<std::sync::Arc<crate::storage::test_database::TestDatabase>>,
    /// Group commit lanes for fenced event appends, shared by every clone
    /// (`events::group_commit`). `None` on the clone a lane runs on, so the
    /// lanes hold no reference to themselves and stop with the last caller.
    event_writer: Option<std::sync::Arc<events::group_commit::EventLogWriter>>,
}

/// Idle time after which a pooled connection is pinged before reuse.
const PING_AFTER_IDLE: std::time::Duration = std::time::Duration::from_secs(30);

/// Pool options shared by the request and background pools.
///
/// sqlx pings every idle connection on checkout by default, which doubles the
/// round trips of every query outside a transaction. With the database a few
/// milliseconds away that ping was close to half of the send-message path. A
/// connection that was in use moments ago is almost certainly alive, so only
/// one idle past `PING_AFTER_IDLE` is checked; a failed ping drops it and the
/// pool hands out another.
/// The longest one statement may run on the server's pools
/// (`DATABASE_STATEMENT_TIMEOUT_SECS`, default 120; `0` turns it off).
///
/// Decision (2026-12-04 hardening): with two request connections per pod, a
/// runaway query holds half the pod's database access and Postgres memory
/// until it ends. Postgres cancels it at this bound instead. It is a startup
/// option of the direct connections; a transaction pooler takes no startup
/// options, so the pooler sets it on its own server connections (the saas
/// PgBouncer's `connect_query`). Migrations turn it off on their connection
/// (`setup/migrations.rs`), so a long index build is not cut.
pub(crate) fn statement_timeout() -> Option<std::time::Duration> {
    static TIMEOUT: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();
    *TIMEOUT.get_or_init(|| {
        let secs = std::env::var("DATABASE_STATEMENT_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(120);
        (secs > 0).then(|| std::time::Duration::from_secs(secs))
    })
}

fn pool_options() -> PgPoolOptions {
    PgPoolOptions::new()
        .test_before_acquire(false)
        .before_acquire(|conn, meta| {
            Box::pin(async move {
                if meta.idle_for >= PING_AFTER_IDLE {
                    sqlx::Connection::ping(conn).await?;
                }
                Ok(true)
            })
        })
}

impl Database {
    pub fn new(pool: PgPool) -> Self {
        Self {
            background_pool: pool.clone(),
            liveness_pool: pool.clone(),
            pool: crate::storage::transaction::TxPool::new(pool),
            blob_store: None,
            test_database: None,
            event_writer: Some(events::group_commit::EventLogWriter::from_env()),
        }
    }

    /// Tie a test's private database to this value and its clones.
    pub fn with_test_database(
        mut self,
        database: std::sync::Arc<crate::storage::test_database::TestDatabase>,
    ) -> Self {
        self.test_database = Some(database);
        self
    }

    /// The test database this value runs on, if any.
    pub(crate) fn test_database(
        &self,
    ) -> Option<&std::sync::Arc<crate::storage::test_database::TestDatabase>> {
        self.test_database.as_ref()
    }

    /// Attach an object-storage blob backend for content offload.
    pub fn with_blob_store(
        mut self,
        blob_store: Option<crate::storage::blob_store::SharedBlobStore>,
    ) -> Self {
        self.blob_store = blob_store;
        self
    }

    /// The configured blob backend, if content offload is enabled.
    pub fn blob_store(&self) -> Option<&crate::storage::blob_store::SharedBlobStore> {
        self.blob_store.as_ref()
    }

    /// Create database connection pools from URL, configured from the environment.
    ///
    /// Multi-instance sizing: set `DATABASE_POOL_MAX = pg_max_connections / N - margin`
    /// where N = number of control-plane instances. The background pool adds
    /// `DATABASE_BACKGROUND_POOL_MAX` on top of that per instance.
    ///
    /// Pool sizes the environment leaves unset are derived from the
    /// database's `max_connections` (see `pool_sizing`). Session-scoped work
    /// (the background pool and its listeners, advisory session locks) runs
    /// on `DATABASE_UNPOOLED_URL` when set, so `DATABASE_URL` may be a
    /// transaction pooler such as PgBouncer.
    pub async fn from_url(database_url: &str) -> Result<Self> {
        let session_url = std::env::var("DATABASE_UNPOOLED_URL")
            .ok()
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty());
        let mut config = DatabasePoolConfig::from_env();
        let explicit = pool_sizing::ExplicitSizes::from_env();
        if !explicit.all() {
            let probe_url = session_url.as_deref().unwrap_or(database_url);
            match pool_sizing::read_limits(probe_url).await {
                Ok(limits) => {
                    let instances = env_or("EXPECTED_INSTANCES", 1u32).max(1);
                    let other_clients = pool_sizing::other_clients(
                        limits,
                        std::env::var("DATABASE_RESERVED_CONNECTIONS")
                            .ok()
                            .as_deref(),
                    );
                    let share = pool_sizing::process_share(limits, instances, other_clients);
                    let fits = pool_sizing::fit(&mut config, explicit, share);
                    tracing::info!(
                        max_connections = limits.max_connections,
                        reserved = limits.reserved,
                        other_clients,
                        instances,
                        share,
                        request = config.max_connections,
                        background = config.background_max_connections,
                        liveness = config.liveness_max_connections,
                        "Database pools sized from the database's connection limit"
                    );
                    if !fits {
                        tracing::warn!(
                            max_connections = limits.max_connections,
                            instances,
                            share,
                            "The database's connection limit is too small for this many \
                             server processes; pools use their minimum sizes. Raise \
                             max_connections or lower EXPECTED_INSTANCES."
                        );
                    }
                }
                Err(error) => tracing::warn!(
                    error = %error.with_causes(),
                    "Could not read the database's connection limit; unset pool sizes use defaults"
                ),
            }
        }
        let direct: sqlx::postgres::PgConnectOptions = database_url.parse()?;
        let session = match session_url.as_deref() {
            Some(url) => url.parse()?,
            None => direct.clone(),
        };
        let with_timeout = |options: sqlx::postgres::PgConnectOptions| match statement_timeout() {
            Some(timeout) => {
                options.options([("statement_timeout", timeout.as_millis().to_string())])
            }
            None => options,
        };
        let session = with_timeout(session);
        let pooled = match pool_sizing::pooler_address()? {
            Some((host, port)) => {
                tracing::info!(%host, port, "Request and liveness pools go through a connection pooler");
                pool_sizing::through_pooler(direct, &host, port)
            }
            None => with_timeout(direct),
        };
        Self::connect_with_options(pooled, session, config).await
    }

    /// Create database connection pools from an explicit configuration.
    ///
    /// Builds two pools over the same database (EVE-1081). Production showed
    /// four independent background loops — the durable scheduler, the observer
    /// scoring worker and the sweeps around them — reporting
    /// `pool timed out while waiting for an open connection` within two seconds
    /// of each other, sharing a trace with user-facing 500s. They were all
    /// waiting on the one process-wide pool, so whatever saturated it failed
    /// every consumer at the same instant. A separate small pool means a
    /// request burst can no longer take the sweeps down with it, and the
    /// sweeps can no longer consume the connections requests need.
    pub async fn connect_with_config(
        database_url: &str,
        config: DatabasePoolConfig,
    ) -> Result<Self> {
        Self::connect_with_urls(database_url, None, config).await
    }

    /// [`Self::connect_with_config`], with the background pool on
    /// `session_url` when given: it hosts `LISTEN` and session advisory locks,
    /// which a transaction pooler on `database_url` would break.
    pub async fn connect_with_urls(
        database_url: &str,
        session_url: Option<&str>,
        config: DatabasePoolConfig,
    ) -> Result<Self> {
        let pooled: sqlx::postgres::PgConnectOptions = database_url.parse()?;
        let session = match session_url {
            Some(url) => url.parse()?,
            None => pooled.clone(),
        };
        Self::connect_with_options(pooled, session, config).await
    }

    /// Pools from connect options: request and liveness on `pooled`, the
    /// background pool on `session`.
    async fn connect_with_options(
        pooled: sqlx::postgres::PgConnectOptions,
        session: sqlx::postgres::PgConnectOptions,
        config: DatabasePoolConfig,
    ) -> Result<Self> {
        let pool = pool_options()
            .max_connections(config.max_connections)
            .min_connections(config.min_connections)
            .acquire_timeout(config.acquire_timeout)
            .idle_timeout(config.idle_timeout)
            .connect_with(pooled.clone())
            .await?;

        // Lazy: the background pool must not add a second round of connects to
        // startup, and its first sweep tick is seconds away regardless.
        let background_pool = if config.background_max_connections == 0 {
            pool.clone()
        } else {
            pool_options()
                .max_connections(config.background_max_connections)
                .min_connections(1)
                .acquire_timeout(config.background_acquire_timeout)
                .idle_timeout(config.idle_timeout)
                .connect_lazy_with(session)
        };

        // Eager and warm: a renewal must never wait for a connect either.
        let liveness_pool = if config.liveness_max_connections == 0 {
            pool.clone()
        } else {
            pool_options()
                .max_connections(config.liveness_max_connections)
                .min_connections(config.liveness_max_connections)
                .acquire_timeout(config.acquire_timeout)
                .idle_timeout(None)
                .connect_lazy_with(pooled)
        };

        tracing::info!(
            max_connections = config.max_connections,
            min_connections = config.min_connections,
            acquire_timeout_secs = config.acquire_timeout.as_secs(),
            idle_timeout_secs = config.idle_timeout.as_secs(),
            background_max_connections = config.background_max_connections,
            background_acquire_timeout_secs = config.background_acquire_timeout.as_secs(),
            liveness_max_connections = config.liveness_max_connections,
            "Database connection pool initialized"
        );

        Ok(Self {
            pool: crate::storage::transaction::TxPool::new(pool),
            background_pool,
            liveness_pool,
            blob_store: None,
            test_database: None,
            event_writer: Some(events::group_commit::EventLogWriter::from_env()),
        })
    }

    /// The request pool: short acquire timeout, sized for HTTP handlers.
    ///
    /// Queries run on it directly bypass the current command transaction;
    /// prefer the repository methods, which run on `tx_pool`.
    pub fn pool(&self) -> &PgPool {
        self.pool.raw()
    }

    /// The request pool as repository methods use it: inside a command
    /// transaction, queries run on that transaction's connection.
    pub fn tx_pool(&self) -> &crate::storage::transaction::TxPool {
        &self.pool
    }

    /// The background pool: small and patient, for sweeps and workers that no
    /// caller is waiting on.
    pub fn background_pool(&self) -> &PgPool {
        &self.background_pool
    }

    /// The pool actor lease renewals run on; see
    /// `DatabasePoolConfig::liveness_max_connections`.
    pub fn liveness_pool(&self) -> &PgPool {
        &self.liveness_pool
    }

    /// A view of this database whose queries run on the background pool.
    ///
    /// Every repository method takes `&self.pool`, so handing a background loop
    /// this value routes its whole call graph off the request pool without
    /// touching a single query.
    pub fn for_background(&self) -> Self {
        Self {
            pool: crate::storage::transaction::TxPool::new(self.background_pool.clone()),
            background_pool: self.background_pool.clone(),
            liveness_pool: self.liveness_pool.clone(),
            blob_store: self.blob_store.clone(),
            test_database: self.test_database.clone(),
            event_writer: self.event_writer.clone(),
        }
    }

    /// This database without group commit lanes: what a lane itself runs on.
    pub(crate) fn without_writer(&self) -> Self {
        Self {
            event_writer: None,
            ..self.clone()
        }
    }
}

mod session_command;

mod stuck_agents;
pub use stuck_agents::{NewStuckNotice, StuckNoticeRow, TurnWatchChange, TurnWatchRow};

mod worker_ingress;
