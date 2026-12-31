//! Durable feed custody and fenced, fair per-organization delivery lanes.

use chrono::{DateTime, Utc};
use everruns_contracts::dataplane::{FeedBatch, FeedRecord};
use serde_json::Value;
use uuid::Uuid;

use super::Database;

#[derive(sqlx::FromRow)]
pub struct DpFeedInboxRecord {
    pub id: i64,
    pub source: String,
    pub incarnation: i64,
    pub data_plane: String,
    pub shard: String,
    pub org_id: Option<i64>,
    pub scope: String,
    pub body: Value,
    pub core_done: bool,
    pub post_step: i16,
    pub event_after: Option<i32>,
}

pub struct DpFeedInboxClaim {
    pub lease: Uuid,
    pub record: DpFeedInboxRecord,
    /// Monotonic budget starts before claim I/O, so a paused task cannot
    /// resume with a fresh timeout after its database lease has expired.
    pub deadline: tokio::time::Instant,
}

impl Database {
    /// The source row serializes concurrent/retried batches. Membership and
    /// placement are authorized in bulk inside this transaction.
    /// The inbox capacity trigger and source cursor commit together.
    pub async fn dp_enqueue_feed(
        &self,
        batch: &FeedBatch,
        cursor: &str,
        records: &[(Option<i64>, FeedRecord)],
    ) -> anyhow::Result<(u64, u32)> {
        let incarnation = i64::try_from(batch.incarnation)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO dp_feed_sources (source, incarnation, stored_index, stored_ordinal) VALUES ($1, $2, 0, 0) ON CONFLICT DO NOTHING")
            .bind(cursor).bind(incarnation).execute(&mut *tx).await?;
        let stored: (i64, i64) = sqlx::query_as("SELECT stored_index, stored_ordinal FROM dp_feed_sources WHERE source = $1 AND incarnation = $2 FOR UPDATE")
            .bind(cursor).bind(incarnation).fetch_one(&mut *tx).await?;
        let mut through = (u64::try_from(stored.0)?, u32::try_from(stored.1)?);
        // Pair with to-v1's FOR UPDATE lock: an org cannot leave while the
        // CP owns delayed pointers/projections, nor be enqueued after leaving.
        let ids: Vec<i64> = records
            .iter()
            .flat_map(|(org, record)| {
                let mut ids = org.iter().copied().collect::<Vec<_>>();
                if let everruns_contracts::dataplane::Record::Health { orgs, .. } = &record.record {
                    ids.extend(
                        orgs.iter().filter_map(|org| {
                            crate::domains::data_plane::org_internal(&org.org_id)
                        }),
                    );
                }
                ids
            })
            .collect();
        let live: Vec<i64> = sqlx::query_scalar("SELECT p.org_id FROM dp_orgs p LEFT JOIN dp_link_credential_aliases a ON a.alias_data_plane_id = p.data_plane_id WHERE p.org_id = ANY($1) AND p.returned_at IS NULL AND COALESCE(a.data_plane_id, p.data_plane_id) = COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2) ORDER BY p.org_id FOR SHARE OF p")
            .bind(&ids).bind(&batch.data_plane).fetch_all(&mut *tx).await?;
        let live: std::collections::HashSet<i64> = live.into_iter().collect();
        let mut queued = Vec::new();
        for (org, record) in records {
            let org = org.filter(|id| live.contains(id));
            if (record.index, record.ordinal) <= through {
                continue;
            }
            through = (record.index, record.ordinal);
            if org.is_none()
                && !matches!(
                    record.record,
                    everruns_contracts::dataplane::Record::Health { .. }
                )
            {
                continue;
            }
            let mut accepted = record.clone();
            if let everruns_contracts::dataplane::Record::Health { orgs, .. } = &mut accepted.record
            {
                orgs.retain(|org| {
                    crate::domains::data_plane::org_internal(&org.org_id)
                        .is_some_and(|id| live.contains(&id))
                });
            }
            if let everruns_contracts::dataplane::Record::Health { minute_unix_ms, .. } =
                &record.record
                && *minute_unix_ms > 0
            {
                self.dp_choose_health_owner(
                    cursor,
                    incarnation,
                    (i64::try_from(record.index)?, i64::from(record.ordinal)),
                    *minute_unix_ms,
                    &mut tx,
                )
                .await?;
            }
            queued.push(serde_json::json!({
                "record_index": i64::try_from(record.index)?,
                "record_ordinal": i64::from(record.ordinal),
                "org_id": org,
                "scope": org.map_or_else(|| format!("health:{cursor}"), |id| format!("org:{id}")),
                "body": accepted,
                // Legacy pointers remain on their source until paged effects
                // finish; a small mutable pointer is not durable payload custody.
                "ack_blocking": matches!(&record.record, everruns_contracts::dataplane::Record::Events { custody: None, .. }),
                "needs_effects": matches!(&record.record,
                    everruns_contracts::dataplane::Record::Usage { .. }
                    | everruns_contracts::dataplane::Record::Event { .. }
                    | everruns_contracts::dataplane::Record::Events { .. }
                    | everruns_contracts::dataplane::Record::TaskTransition { .. }),
            }));
        }
        if !queued.is_empty() {
            let queued = Value::Array(queued);
            // Wake rows are separate from long-running worker lease locks.
            // Their INSERT trigger creates only genuinely new lease rows;
            // an existing scope's custody never waits for its core transaction.
            sqlx::query("INSERT INTO dp_feed_inbox_wakes (scope, post, ready_at) SELECT DISTINCT item.scope, post, now() FROM jsonb_to_recordset($1) AS item(scope text, needs_effects boolean) CROSS JOIN (VALUES (FALSE), (TRUE)) phases(post) WHERE NOT post OR item.needs_effects ORDER BY item.scope, post ON CONFLICT (scope, post) DO UPDATE SET ready_at = LEAST(dp_feed_inbox_wakes.ready_at, now())")
                .bind(&queued).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO dp_feed_inbox (source, incarnation, record_index, record_ordinal, data_plane, shard, org_id, scope, body, bytes, needs_effects, ack_blocking) SELECT $1, $2, item.record_index, item.record_ordinal, COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $3), $3), $4, item.org_id, item.scope, item.body, octet_length(item.body::text), item.needs_effects, item.ack_blocking FROM jsonb_to_recordset($5) AS item(record_index bigint, record_ordinal bigint, org_id bigint, scope text, body jsonb, needs_effects boolean, ack_blocking boolean) ON CONFLICT (source, incarnation, record_index, record_ordinal) DO NOTHING")
                .bind(cursor).bind(incarnation).bind(&batch.data_plane).bind(&batch.source).bind(queued).execute(&mut *tx).await?;
        }
        // `completed` rows beyond this barrier are durable receipts. A feed
        // retry cannot re-insert already finished Usage/listener work while an
        // earlier old pointer still owns its mutable source history.
        let barrier: Option<(i64, i64)> = sqlx::query_as("SELECT record_index, record_ordinal FROM dp_feed_inbox WHERE source = $1 AND incarnation = $2 AND ack_blocking AND NOT completed ORDER BY record_index, record_ordinal LIMIT 1")
            .bind(cursor).bind(incarnation).fetch_optional(&mut *tx).await?;
        if let Some((index, ordinal)) = barrier {
            let barrier = (u64::try_from(index)?, u32::try_from(ordinal)?);
            through = batch
                .records
                .iter()
                .map(|record| (record.index, record.ordinal))
                .take_while(|position| *position < barrier)
                .last()
                .unwrap_or((u64::try_from(stored.0)?, u32::try_from(stored.1)?))
                .max((u64::try_from(stored.0)?, u32::try_from(stored.1)?));
        }
        sqlx::query("UPDATE dp_feed_sources SET stored_index = $3, stored_ordinal = $4, updated_at = now() WHERE source = $1 AND incarnation = $2")
            .bind(cursor).bind(incarnation).bind(i64::try_from(through.0)?).bind(i64::from(through.1)).execute(&mut *tx).await?;
        // A source cursor retires only finished receipts at/below that Ack.
        // Unfinished modern escrow jobs keep their independent durable custody.
        sqlx::query("DELETE FROM dp_feed_inbox WHERE source = $1 AND incarnation = $2 AND completed AND (record_index, record_ordinal) <= ($3, $4)")
            .bind(cursor).bind(incarnation).bind(i64::try_from(through.0)?).bind(i64::from(through.1)).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(through)
    }

    /// One lane, hence one org, per claim. last_served_at rotates busy orgs
    /// behind other due orgs. Postprocessing preserves FIFO; core retries may
    /// yield to a later parent/subagent record instead of deadlocking on it.
    pub async fn dp_claim_feed(&self, post: bool) -> anyhow::Result<Option<DpFeedInboxClaim>> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(45);
        let mut tx = self.pool.begin().await?;
        let scope: Option<String> = sqlx::query_scalar("SELECT l.scope FROM dp_feed_inbox_lanes l JOIN dp_feed_inbox_wakes w USING (scope, post) WHERE l.post = $1 AND w.ready_at <= now() AND l.leased_until <= now() ORDER BY l.last_served_at, l.scope FOR UPDATE OF l SKIP LOCKED LIMIT 1")
            .bind(post).fetch_optional(&mut *tx).await?;
        let Some(scope) = scope else {
            return Ok(None);
        };
        let lease = Uuid::new_v4();
        sqlx::query("UPDATE dp_feed_inbox_lanes SET lease = $3, leased_until = now() + interval '60 seconds', last_served_at = now() WHERE scope = $1 AND post = $2")
            .bind(&scope).bind(post).bind(lease).execute(&mut *tx).await?;
        let query: &'static str = if post {
            "SELECT id, source, incarnation, data_plane, shard, org_id, scope, body, core_done, post_step, event_after FROM dp_feed_inbox WHERE scope = $1 AND NOT completed AND needs_effects ORDER BY id LIMIT 1"
        } else {
            "SELECT current.id, current.source, current.incarnation, current.data_plane, current.shard, current.org_id, current.scope, current.body, current.core_done, current.post_step, current.event_after FROM dp_feed_inbox current WHERE current.scope = $1 AND NOT current.completed AND NOT current.core_done AND current.available_at <= now() AND (current.projection_session IS NULL OR NOT EXISTS (SELECT 1 FROM dp_feed_inbox earlier WHERE earlier.scope = current.scope AND earlier.projection_session = current.projection_session AND NOT earlier.completed AND NOT earlier.core_done AND earlier.id < current.id)) ORDER BY current.id LIMIT 1"
        };
        let record: Option<DpFeedInboxRecord> = sqlx::query_as(query)
            .bind(&scope)
            .fetch_optional(&mut *tx)
            .await?;
        if post && let Some(record) = record.as_ref() {
            if !record.core_done {
                // An earlier event's core receipt is still pending. Later
                // events cannot overtake it, including during a DB retry.
                sqlx::query("UPDATE dp_feed_inbox_lanes SET lease = NULL, leased_until = '-infinity' WHERE scope = $1 AND post")
                    .bind(&scope).execute(&mut *tx).await?;
                tx.commit().await?;
                self.dp_refresh_feed_wakes(&scope).await?;
                return Ok(None);
            }
            let ready: bool =
                sqlx::query_scalar("SELECT available_at <= now() FROM dp_feed_inbox WHERE id = $1")
                    .bind(record.id)
                    .fetch_one(&mut *tx)
                    .await?;
            if !ready {
                sqlx::query("UPDATE dp_feed_inbox_lanes SET lease = NULL, leased_until = '-infinity' WHERE scope = $1 AND post = $2")
                    .bind(&scope).bind(post).execute(&mut *tx).await?;
                tx.commit().await?;
                self.dp_refresh_feed_wakes(&scope).await?;
                return Ok(None);
            }
        }
        if record.is_none() {
            sqlx::query("UPDATE dp_feed_inbox_lanes SET lease = NULL, leased_until = '-infinity' WHERE scope = $1 AND post = $2")
                .bind(&scope).bind(post).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        if record.is_none() {
            self.dp_refresh_feed_wakes(&scope).await?;
        }
        Ok(record.map(|record| DpFeedInboxClaim {
            lease,
            record,
            deadline,
        }))
    }

    /// Must be the first operation inside the core/completion transaction.
    /// Holding this row lock fences a replacement claimant until commit.
    pub async fn dp_lock_feed_claim(&self, claim: &DpFeedInboxClaim) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed claim requires transaction"
        );
        Ok(sqlx::query_scalar::<_, String>("SELECT scope FROM dp_feed_inbox_lanes WHERE scope = $1 AND post = $2 AND lease = $3 AND leased_until > now() FOR UPDATE")
            .bind(&claim.record.scope).bind(claim.record.core_done).bind(claim.lease).fetch_optional(&self.pool).await?.is_some())
    }

    /// Receipts, monetary projections and release of the claim share the
    /// caller's transaction. A failed or expired owner cannot delete work.
    pub async fn dp_finish_feed_claim(
        &self,
        claim: &DpFeedInboxClaim,
        complete: bool,
        post_step: i16,
        event_after: Option<i32>,
    ) -> anyhow::Result<()> {
        if complete {
            // Completion is independent of source Ack. Keep a receipt beyond
            // an unacknowledged legacy prefix, and exclude it from both lanes.
            sqlx::query("UPDATE dp_feed_inbox SET completed = TRUE, core_done = TRUE, needs_effects = FALSE WHERE id = $1")
                .bind(claim.record.id).execute(&self.pool).await?;
            sqlx::query("DELETE FROM dp_feed_inbox AS inbox USING dp_feed_sources AS source WHERE inbox.id = $1 AND source.source = inbox.source AND source.incarnation = inbox.incarnation AND (inbox.record_index, inbox.record_ordinal) <= (source.stored_index, source.stored_ordinal)")
                .bind(claim.record.id).execute(&self.pool).await?;
        } else {
            sqlx::query("UPDATE dp_feed_inbox SET core_done = TRUE, post_step = $2, event_after = $3, available_at = now(), attempts = 0, first_failed_at = NULL, last_error = NULL WHERE id = $1")
                .bind(claim.record.id).bind(post_step).bind(event_after).execute(&self.pool).await?;
        }
        self.dp_release_feed_claim(claim).await
    }

    pub async fn dp_fail_feed_claim(
        &self,
        claim: &DpFeedInboxClaim,
        error: &str,
    ) -> anyhow::Result<()> {
        // Bound diagnostics. No monetary record is parked or acknowledged away:
        // it remains in durable custody and retries until it can be processed.
        sqlx::query("UPDATE dp_feed_inbox SET attempts = LEAST(attempts + 1, 1000000), first_failed_at = COALESCE(first_failed_at, now()), last_error = $2, available_at = now() + make_interval(secs => LEAST(60.0, power(2.0, LEAST(attempts, 6)))) WHERE id = $1")
            .bind(claim.record.id).bind(error.chars().take(2048).collect::<String>()).execute(&self.pool).await?;
        self.dp_release_feed_claim(claim).await
    }

    pub async fn dp_release_feed_claim(&self, claim: &DpFeedInboxClaim) -> anyhow::Result<()> {
        sqlx::query("UPDATE dp_feed_inbox_lanes SET lease = NULL, leased_until = '-infinity' WHERE scope = $1 AND post = $2 AND lease = $3")
            .bind(&claim.record.scope).bind(claim.record.core_done).bind(claim.lease).execute(&self.pool).await?;
        Ok(())
    }

    /// A short transaction, separate from monetary/projection work. Ingest
    /// locks these same wake rows before inserting inbox rows, so the fresh
    /// queue snapshot cannot overwrite a concurrent producer's wakeup.
    /// Existing needs_effects rows keep post awake even before core_done;
    /// a crash between core commit and this refresh never strands post work.
    pub async fn dp_refresh_feed_wakes(&self, scope: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !crate::storage::transaction::in_transaction(),
            "wake refresh must follow the core transaction"
        );
        let mut tx = self.pool.begin().await?;
        let _: Vec<bool> = sqlx::query_scalar(
            "SELECT post FROM dp_feed_inbox_wakes WHERE scope = $1 ORDER BY post FOR UPDATE",
        )
        .bind(scope)
        .fetch_all(&mut *tx)
        .await?;
        let (core, post): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = sqlx::query_as("SELECT (SELECT min(current.available_at) FROM dp_feed_inbox current WHERE current.scope = $1 AND NOT current.completed AND NOT current.core_done AND (current.projection_session IS NULL OR NOT EXISTS (SELECT 1 FROM dp_feed_inbox earlier WHERE earlier.scope=current.scope AND earlier.projection_session=current.projection_session AND NOT earlier.completed AND NOT earlier.core_done AND earlier.id<current.id))), (SELECT CASE WHEN core_done THEN available_at ELSE GREATEST(available_at, now() + interval '100 milliseconds') END FROM dp_feed_inbox WHERE scope = $1 AND NOT completed AND needs_effects ORDER BY id LIMIT 1)")
            .bind(scope).fetch_one(&mut *tx).await?;
        sqlx::query("UPDATE dp_feed_inbox_wakes SET ready_at = COALESCE(CASE WHEN post THEN $3::timestamptz ELSE $2::timestamptz END, 'infinity'::timestamptz) WHERE scope = $1")
            .bind(scope).bind(core).bind(post).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Called under the short preflight lease lock before external effects.
    /// A superseded/deleted stage is not an executable intent anymore.
    pub async fn dp_feed_claim_matches(&self, claim: &DpFeedInboxClaim) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed preflight requires transaction"
        );
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM dp_feed_inbox WHERE id = $1 AND NOT completed AND core_done = $2 AND post_step = $3 AND event_after IS NOT DISTINCT FROM $4)")
            .bind(claim.record.id).bind(claim.record.core_done).bind(claim.record.post_step).bind(claim.record.event_after).fetch_one(&self.pool).await?)
    }
    async fn dp_choose_health_owner(
        &self,
        cursor: &str,
        inc: i64,
        pos: (i64, i64),
        at_ms: i64,
        tx: &mut crate::storage::transaction::DbTx,
    ) -> anyhow::Result<()> {
        let minute = chrono::DateTime::from_timestamp_millis(at_ms)
            .ok_or_else(|| anyhow::anyhow!("Health minute is outside timestamp range"))?;
        let minute = super::timeline_minute(minute);
        let report_id = format!("{}:{inc}:{}:{}:{cursor}", cursor.len(), pos.0, pos.1);
        sqlx::query("INSERT INTO monitoring_shard_report_owners(shard,minute,report_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(cursor).bind(minute).bind(report_id).execute(&mut **tx).await?;
        Ok(())
    }
}
