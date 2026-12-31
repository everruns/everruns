// Event retention background job
// Decision: Archive events older than EVENT_RETENTION_DAYS to archived_events table
// Decision: Uses session variable app.archival_bypass to bypass append-only trigger
// Decision: Processes in batches to avoid long-running transactions

use crate::background::cluster_jobs::ClusterJob;
use everruns_contracts::error_causes::WithCauses as _;
use sqlx::PgPool;
use std::time::Duration;
use tracing::{debug, error, info};

/// Default retention period in days (0 = disabled)
const DEFAULT_RETENTION_DAYS: u64 = 0;

/// Max events to archive per batch
const BATCH_SIZE: i64 = 1000;

/// Read EVENT_RETENTION_DAYS from env. Returns 0 (disabled) if unset.
pub fn retention_days_from_env() -> u64 {
    std::env::var("EVENT_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_RETENTION_DAYS)
}

/// Durable schedule name of the event retention job.
pub const EVENT_RETENTION_SCHEDULE: &str = "event-retention";
/// Activity type the event retention schedule enqueues.
pub const EVENT_RETENTION_ACTIVITY: &str = "event_retention";

/// Event retention as a cluster-once job (`cluster_jobs.rs`): every hour,
/// archive events older than the configured retention period. Disabled
/// without a PostgreSQL pool or with a retention of 0 days.
pub fn retention_job(pool: Option<PgPool>, retention_days: u64) -> ClusterJob {
    let disabled = ClusterJob::disabled(EVENT_RETENTION_SCHEDULE, EVENT_RETENTION_ACTIVITY);
    if retention_days == 0 {
        info!("Event retention disabled (EVENT_RETENTION_DAYS=0 or unset)");
        return disabled;
    }
    let Some(pool) = pool else {
        return disabled;
    };
    info!(retention_days, "Scheduling event retention");
    ClusterJob::every(
        EVENT_RETENTION_SCHEDULE,
        EVENT_RETENTION_ACTIVITY,
        "Archives session events older than EVENT_RETENTION_DAYS.",
        Duration::from_secs(3600),
        move || {
            let pool = pool.clone();
            Box::pin(async move {
                match archive_old_events(&pool, retention_days).await {
                    Ok(count) if count > 0 => {
                        info!(archived = count, retention_days, "Archived old events");
                    }
                    Ok(_) => debug!("No events to archive"),
                    Err(e) => error!(error = %e.with_causes(), "Event retention job failed"),
                }
            })
        },
    )
}

/// Archive events older than `retention_days` from `events` to `archived_events`.
/// Returns the total number of events archived.
async fn archive_old_events(pool: &PgPool, retention_days: u64) -> Result<i64, sqlx::Error> {
    let cutoff = chrono::Utc::now() - chrono::Duration::days(retention_days as i64);
    let mut total_archived: i64 = 0;

    loop {
        let mut tx = everruns_durable::begin_transaction(pool).await?;

        // Copy batch to archived_events
        let inserted = sqlx::query_scalar::<_, i64>(
            "WITH batch AS (
                SELECT id, session_id, sequence, event_type, data, ts, context, metadata, tags, created_at
                FROM events
                WHERE created_at < $1
                ORDER BY created_at
                LIMIT $2
            ),
            inserted AS (
                INSERT INTO archived_events (id, session_id, sequence, event_type, data, ts, context, metadata, tags, created_at)
                SELECT id, session_id, sequence, event_type, data, ts, context, metadata, tags, created_at
                FROM batch
                ON CONFLICT (id) DO NOTHING
                RETURNING 1
            )
            SELECT COUNT(*)::bigint FROM inserted",
        )
        .bind(cutoff)
        .bind(BATCH_SIZE)
        .fetch_one(&mut *tx)
        .await?;

        if inserted == 0 {
            tx.rollback().await?;
            break;
        }

        // Enable archival bypass and delete the archived events
        sqlx::query("SET LOCAL app.archival_bypass = 'true'")
            .execute(&mut *tx)
            .await?;

        let deleted = sqlx::query_scalar::<_, i64>(
            "WITH batch AS (
                SELECT id FROM events
                WHERE created_at < $1
                ORDER BY created_at
                LIMIT $2
            )
            DELETE FROM events WHERE id IN (SELECT id FROM batch)
            RETURNING 1",
        )
        .bind(cutoff)
        .bind(BATCH_SIZE)
        .fetch_all(&mut *tx)
        .await?;

        everruns_durable::commit_transaction(tx).await?;

        let batch_count = deleted.len() as i64;
        total_archived += batch_count;

        if batch_count < BATCH_SIZE {
            break;
        }

        // Brief pause between batches to reduce lock contention
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Ok(total_archived)
}

// Compile-time sanity checks
const _: () = {
    assert!(DEFAULT_RETENTION_DAYS == 0, "default should be disabled");
    assert!(
        BATCH_SIZE > 0 && BATCH_SIZE <= 10000,
        "batch size out of range"
    );
};
