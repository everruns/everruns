// PostgreSQL repository: the shared channel host's bindings, delivery keys
// and pending deliveries (migration 210).
//
// Decisions:
// - Binding is `INSERT .. ON CONFLICT DO NOTHING` followed by a read, so the
//   first writer wins and every caller learns the winner.
// - Delivery keys older than a day are pruned by the next sighting on the same
//   channel: no reaper, and the index on (channel_id, seen_at) keeps it cheap.
// - A pending delivery is claimable once its lease ran out; claiming and
//   renewing set the holder, so two instances never run one delivery.
// - Recovery gives up (2026-12-01 incident: one delivery's replay ran every
//   API server out of memory at boot, and its lease passed from server to
//   server). Each claim counts an attempt, a release for an unavailable
//   channel gives it back, and a row claimed too often or too old is marked
//   abandoned and kept, never deleted.

use super::Database;
use anyhow::Result;
use std::time::Duration;
use uuid::Uuid;

/// One reply still owed to a platform.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChannelPendingDeliveryRow {
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub input_message_id: String,
    pub target: serde_json::Value,
    pub after_sequence: i64,
}

/// Claims after which a pending delivery is abandoned. A normal restart
/// during a long turn costs one; a delivery that crashes its process costs
/// one per crash.
pub const MAX_RECOVERY_ATTEMPTS: i32 = 5;

/// Age after which a pending delivery is abandoned rather than recovered: a
/// reply this late is not worth posting.
pub const MAX_RECOVERY_AGE: Duration = Duration::from_secs(24 * 60 * 60);

fn interval_secs(lease: Duration) -> f64 {
    lease.as_secs_f64()
}

impl Database {
    pub async fn channel_delivery_checkpoint(
        &self,
        session_id: Uuid,
        input_message_id: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar::<_, Option<serde_json::Value>>(
            "SELECT checkpoint FROM channel_pending_deliveries WHERE session_id = $1 AND input_message_id = $2",
        ).bind(session_id).bind(input_message_id).fetch_optional(&self.pool).await?.flatten())
    }

    pub async fn save_channel_delivery_checkpoint(
        &self,
        session_id: Uuid,
        input_message_id: &str,
        holder: &str,
        checkpoint: &serde_json::Value,
    ) -> Result<()> {
        // THREAT[TM-DURABLE-016]: an expired owner cannot checkpoint or send another part.
        let result = sqlx::query(
            "UPDATE channel_pending_deliveries SET checkpoint = $4 WHERE session_id = $1 AND input_message_id = $2 AND holder = $3 AND lease_until > NOW()",
        ).bind(session_id).bind(input_message_id).bind(holder).bind(checkpoint).execute(&self.pool).await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "delivery lease is no longer held"
        );
        Ok(())
    }

    pub async fn complete_channel_delivery(
        &self,
        session_id: Uuid,
        input_message_id: &str,
        holder: &str,
    ) -> Result<()> {
        let result = sqlx::query(
            "DELETE FROM channel_pending_deliveries WHERE session_id = $1 AND input_message_id = $2 AND holder = $3 AND lease_until > NOW()",
        ).bind(session_id).bind(input_message_id).bind(holder).execute(&self.pool).await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "delivery lease is no longer held"
        );
        Ok(())
    }

    /// The session bound to `binding_key` on a channel. A binding to a
    /// deleted session reads as no binding, so the next message starts a new
    /// session.
    pub async fn channel_binding(
        &self,
        channel_id: Uuid,
        binding_key: &str,
    ) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT b.session_id FROM channel_bindings b \
             JOIN sessions s ON s.id = b.session_id AND s.deleted_at IS NULL \
             WHERE b.channel_id = $1 AND b.binding_key = $2",
        )
        .bind(channel_id)
        .bind(binding_key)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Bind `binding_key` to `session_id` unless it is bound already; returns
    /// the session it is bound to afterwards. A binding left by a deleted
    /// session is taken over.
    pub async fn bind_channel_session(
        &self,
        channel_id: Uuid,
        binding_key: &str,
        session_id: Uuid,
    ) -> Result<Uuid> {
        Ok(sqlx::query_scalar::<_, Uuid>(
            r#"
            INSERT INTO channel_bindings (channel_id, binding_key, session_id)
            VALUES ($1, $2, $3)
            ON CONFLICT (channel_id, binding_key) DO UPDATE
              SET session_id = CASE
                  WHEN EXISTS (
                      SELECT 1 FROM sessions s
                      WHERE s.id = channel_bindings.session_id AND s.deleted_at IS NULL
                  ) THEN channel_bindings.session_id
                  ELSE EXCLUDED.session_id
              END
            RETURNING session_id
            "#,
        )
        .bind(channel_id)
        .bind(binding_key)
        .bind(session_id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Record a platform delivery key: `true` the first time it is seen.
    pub async fn record_channel_delivery_key(
        &self,
        channel_id: Uuid,
        dedup_key: &str,
    ) -> Result<bool> {
        let inserted = sqlx::query_scalar::<_, i32>(
            r#"
            WITH pruned AS (
                DELETE FROM channel_seen
                WHERE channel_id = $1 AND seen_at < NOW() - INTERVAL '1 day'
            )
            INSERT INTO channel_seen (channel_id, dedup_key)
            VALUES ($1, $2)
            ON CONFLICT (channel_id, dedup_key) DO NOTHING
            RETURNING 1
            "#,
        )
        .bind(channel_id)
        .bind(dedup_key)
        .fetch_optional(&self.pool)
        .await?;
        Ok(inserted.is_some())
    }

    /// Save a pending delivery held by `holder` for `lease`.
    pub async fn save_channel_pending_delivery(
        &self,
        row: &ChannelPendingDeliveryRow,
        holder: &str,
        lease: Duration,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO channel_pending_deliveries
                (session_id, input_message_id, channel_id, target, after_sequence, holder, lease_until)
            VALUES ($1, $2, $3, $4, $5, $6, NOW() + make_interval(secs => $7))
            ON CONFLICT (session_id, input_message_id) DO NOTHING
            "#,
        )
        .bind(row.session_id)
        .bind(&row.input_message_id)
        .bind(row.channel_id)
        .bind(&row.target)
        .bind(row.after_sequence)
        .bind(holder)
        .bind(interval_secs(lease))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Extend `holder`'s lease on a delivery it runs.
    pub async fn renew_channel_pending_delivery(
        &self,
        session_id: Uuid,
        input_message_id: &str,
        holder: &str,
        lease: Duration,
    ) -> Result<()> {
        let result = sqlx::query(
            r#"
            UPDATE channel_pending_deliveries
            SET lease_until = NOW() + make_interval(secs => $4)
            WHERE session_id = $1 AND input_message_id = $2 AND holder = $3 AND lease_until > NOW()
            "#,
        )
        .bind(session_id)
        .bind(input_message_id)
        .bind(holder)
        .bind(interval_secs(lease))
        .execute(&self.pool)
        .await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "delivery lease is no longer held"
        );
        Ok(())
    }

    /// Clear a delivery whose turn ended.
    pub async fn clear_channel_pending_delivery(
        &self,
        session_id: Uuid,
        input_message_id: &str,
    ) -> Result<()> {
        sqlx::query(
            "DELETE FROM channel_pending_deliveries WHERE session_id = $1 AND input_message_id = $2",
        )
        .bind(session_id)
        .bind(input_message_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Claim every delivery whose lease ran out for `holder`. A delivery
    /// claimed [`MAX_RECOVERY_ATTEMPTS`] times, or older than
    /// [`MAX_RECOVERY_AGE`], is marked abandoned instead and never claimed
    /// again; its row stays for audit.
    pub async fn claim_channel_pending_deliveries(
        &self,
        holder: &str,
        lease: Duration,
    ) -> Result<Vec<ChannelPendingDeliveryRow>> {
        // Give up first: a delivery whose recovery keeps failing (or killing
        // the process doing it) must not be handed to the next server forever.
        let abandoned: Vec<(Uuid, String, i32)> = sqlx::query_as(
            r#"
            UPDATE channel_pending_deliveries
            SET abandoned_at = NOW()
            WHERE abandoned_at IS NULL
              AND lease_until < NOW()
              AND (recovery_attempts >= $1 OR created_at < NOW() - make_interval(secs => $2))
            RETURNING session_id, input_message_id, recovery_attempts
            "#,
        )
        .bind(MAX_RECOVERY_ATTEMPTS)
        .bind(MAX_RECOVERY_AGE.as_secs_f64())
        .fetch_all(&self.pool)
        .await?;
        for (session_id, input_message_id, attempts) in abandoned {
            tracing::warn!(%session_id, %input_message_id, attempts, "channel: pending delivery abandoned after repeated or late recovery; row kept");
        }
        Ok(sqlx::query_as::<_, ChannelPendingDeliveryRow>(
            r#"
            UPDATE channel_pending_deliveries AS pending
            SET holder = $1, lease_until = NOW() + make_interval(secs => $2),
                recovery_attempts = pending.recovery_attempts + 1
            FROM (
                SELECT session_id, input_message_id
                FROM channel_pending_deliveries
                WHERE lease_until < NOW() AND abandoned_at IS NULL
                ORDER BY created_at
                LIMIT 500
                FOR UPDATE SKIP LOCKED
            ) AS expired
            WHERE pending.session_id = expired.session_id
              AND pending.input_message_id = expired.input_message_id
            RETURNING pending.channel_id, pending.session_id, pending.input_message_id,
                pending.target, pending.after_sequence
            "#,
        )
        .bind(holder)
        .bind(interval_secs(lease))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Give a claimed delivery back so a later recovery can take it.
    pub async fn release_channel_pending_delivery(
        &self,
        session_id: Uuid,
        input_message_id: &str,
        holder: &str,
    ) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE channel_pending_deliveries
            SET lease_until = NOW(), recovery_attempts = GREATEST(recovery_attempts - 1, 0)
            WHERE session_id = $1 AND input_message_id = $2 AND holder = $3
            "#,
        )
        .bind(session_id)
        .bind(input_message_id)
        .bind(holder)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Every channel conversation `session_id` is bound to, as
    /// `(channel id, binding key)`, oldest first.
    pub async fn channel_bindings_for_session(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<(Uuid, String)>> {
        Ok(sqlx::query_as::<_, (Uuid, String)>(
            "SELECT channel_id, binding_key FROM channel_bindings \
             WHERE session_id = $1 ORDER BY created_at, binding_key",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The ingress row of a channel by its internal id, for the channel host's
    /// resolver.
    pub async fn get_ingress_channel_by_id(
        &self,
        channel_id: Uuid,
    ) -> Result<Option<crate::storage::IngressChannelRow>> {
        let public_id =
            sqlx::query_scalar::<_, String>("SELECT public_id FROM agent_channels WHERE id = $1")
                .bind(channel_id)
                .fetch_optional(&self.pool)
                .await?;
        match public_id {
            Some(public_id) => self.get_ingress_channel_by_public_id(&public_id).await,
            None => Ok(None),
        }
    }
}

impl Database {
    pub async fn replace_work_chat_share(
        &self,
        channel: Uuid,
        session: Uuid,
        token: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT id FROM sessions WHERE id = $1 AND channel_id = $2 FOR UPDATE")
            .bind(session)
            .bind(channel)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM channel_bindings WHERE channel_id = $1 AND session_id = $2 AND starts_with(binding_key, 'work_chat:share:')").bind(channel).bind(session).execute(&mut *tx).await?;
        if let Some(token) = token {
            sqlx::query("INSERT INTO channel_bindings (channel_id, binding_key, session_id) VALUES ($1, $2, $3)").bind(channel).bind(format!("work_chat:share:{token}")).bind(session).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// The public transcript query does not load private routing/context columns.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WorkChatShareEventRow {
    pub id: everruns_contracts::typed_id::EventId,
    pub sequence: i32,
    pub event_type: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    pub data: serde_json::Value,
}

impl Database {
    /// Anonymous reads never materialize an unbounded message body. Keep the
    /// channel/session index and backward cursor, with a decoded JSON size cap.
    /// Limit candidates before checking size: a run of oversized messages must
    /// not turn one anonymous read into an unbounded scan of their bodies.
    /// Empty payloads retain pagination positions but project to no message.
    pub async fn work_chat_share_events(
        &self,
        session: everruns_contracts::typed_id::SessionId,
        before: Option<i32>,
    ) -> Result<Vec<WorkChatShareEventRow>> {
        sqlx::query_as::<_, WorkChatShareEventRow>(
            "SELECT id, sequence, event_type, ts,
                    CASE WHEN octet_length(data::text) <= 262144
                         THEN data ELSE '{}'::jsonb END AS data
             FROM (
                SELECT id, sequence, event_type, ts, data FROM events
                WHERE session_id = $1
                  AND event_type IN ('input.message', 'output.message.completed')
                  AND ($2::int IS NULL OR sequence < $2)
                ORDER BY sequence DESC LIMIT 101
             ) page ORDER BY sequence ASC",
        )
        .bind(session)
        .bind(before)
        .fetch_all(&self.pool)
        .await
        .map_err(Into::into)
    }
}

// Platform message links (migration channel_message_links). First link wins.
impl Database {
    /// Link a platform message key to a session message, unless linked.
    pub async fn link_channel_message(
        &self,
        channel_id: Uuid,
        message_key: &str,
        session_id: Uuid,
        message_id: &str,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO channel_message_links (channel_id, message_key, session_id, message_id)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (channel_id, message_key) DO NOTHING
            "#,
        )
        .bind(channel_id)
        .bind(message_key)
        .bind(session_id)
        .bind(message_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The session message a platform message key carries.
    pub async fn channel_linked_message(
        &self,
        channel_id: Uuid,
        message_key: &str,
    ) -> Result<Option<(Uuid, String)>> {
        Ok(sqlx::query_as::<_, (Uuid, String)>(
            "SELECT session_id, message_id FROM channel_message_links WHERE channel_id = $1 AND message_key = $2",
        )
        .bind(channel_id)
        .bind(message_key)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The platform message key of a session message, the earliest if several.
    pub async fn channel_message_key(
        &self,
        channel_id: Uuid,
        session_id: Uuid,
        message_id: &str,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            r#"
            SELECT message_key FROM channel_message_links
            WHERE channel_id = $1 AND session_id = $2 AND message_id = $3
            ORDER BY created_at
            LIMIT 1
            "#,
        )
        .bind(channel_id)
        .bind(session_id)
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await?)
    }
}

/// A channel input's reply target (migration channel_input_targets).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChannelInputTargetRow {
    pub input_message_id: String,
    pub message_key: Option<String>,
    pub thread_ref: String,
    pub target: serde_json::Value,
}

// Reply targets recorded when a platform input arrives. The first record of
// an input wins.
impl Database {
    /// Record where the answer to a platform input goes.
    pub async fn record_channel_input_target(
        &self,
        session_id: Uuid,
        input_message_id: &str,
        channel_id: Uuid,
        message_key: Option<&str>,
        thread_ref: &str,
        target: &serde_json::Value,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO channel_input_targets
                (session_id, input_message_id, channel_id, message_key, thread_ref, target)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (session_id, input_message_id) DO NOTHING
            "#,
        )
        .bind(session_id)
        .bind(input_message_id)
        .bind(channel_id)
        .bind(message_key)
        .bind(thread_ref)
        .bind(target)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The reply target of one input of `session` that arrived on `channel_id`.
    pub async fn channel_input_target(
        &self,
        session_id: Uuid,
        channel_id: Uuid,
        input_message_id: &str,
    ) -> Result<Option<ChannelInputTargetRow>> {
        Ok(sqlx::query_as::<_, ChannelInputTargetRow>(
            r#"
            SELECT input_message_id, message_key, thread_ref, target
            FROM channel_input_targets
            WHERE session_id = $1 AND channel_id = $2 AND input_message_id = $3
            "#,
        )
        .bind(session_id)
        .bind(channel_id)
        .bind(input_message_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Whether every platform input of `session` came from a Slack direct
    /// message with one person. The conversation id is the one Slack signed
    /// for the event; ids of direct messages start with `D`, those of
    /// channels and group messages with `C` or `G`. False with no input.
    pub async fn only_slack_direct_messages(&self, session_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar(
            r#"
            SELECT count(*) > 0
               AND bool_and(c.channel_type = 'slack' AND t.target->>'channel_id' LIKE 'D%') IS TRUE
               AND count(DISTINCT t.target->>'channel_id') = 1
            FROM channel_input_targets t
            LEFT JOIN agent_channels c ON c.id = t.channel_id
            WHERE t.session_id = $1
            "#,
        )
        .bind(session_id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// The newest recorded input of `session` on `channel_id`.
    pub async fn latest_channel_input_target(
        &self,
        session_id: Uuid,
        channel_id: Uuid,
    ) -> Result<Option<ChannelInputTargetRow>> {
        Ok(sqlx::query_as::<_, ChannelInputTargetRow>(
            r#"
            SELECT input_message_id, message_key, thread_ref, target
            FROM channel_input_targets
            WHERE session_id = $1 AND channel_id = $2
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(session_id)
        .bind(channel_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The newest recorded input of `session` on `channel_id` received no
    /// later than `at`: the conversation a coordinator was in when it
    /// started a thread.
    pub async fn channel_input_target_before(
        &self,
        session_id: Uuid,
        channel_id: Uuid,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<ChannelInputTargetRow>> {
        Ok(sqlx::query_as::<_, ChannelInputTargetRow>(
            r#"
            SELECT input_message_id, message_key, thread_ref, target
            FROM channel_input_targets
            WHERE session_id = $1 AND channel_id = $2 AND created_at <= $3
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(session_id)
        .bind(channel_id)
        .bind(at)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The newest recorded input of `session` on `channel_id` that is the
    /// platform message `reference` (its key ends in `:<reference>`) or
    /// sits in the thread `reference` starts.
    pub async fn channel_input_target_for_reference(
        &self,
        session_id: Uuid,
        channel_id: Uuid,
        reference: &str,
    ) -> Result<Option<ChannelInputTargetRow>> {
        Ok(sqlx::query_as::<_, ChannelInputTargetRow>(
            r#"
            SELECT input_message_id, message_key, thread_ref, target
            FROM channel_input_targets
            WHERE session_id = $1 AND channel_id = $2
              AND (thread_ref = $3 OR message_key LIKE '%:' || $3)
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(session_id)
        .bind(channel_id)
        .bind(reference)
        .fetch_optional(&self.pool)
        .await?)
    }
}

// Coordinated channel conversations (migration channel_conversations).
impl Database {
    /// A conversation record of a coordinated channel.
    pub async fn channel_conversation(
        &self,
        channel_id: Uuid,
        key: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT record FROM channel_conversations WHERE channel_id = $1 AND conversation_key = $2",
        )
        .bind(channel_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Save a conversation record whole.
    pub async fn save_channel_conversation(
        &self,
        channel_id: Uuid,
        key: &str,
        record: &serde_json::Value,
        work_sessions: &[String],
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO channel_conversations (channel_id, conversation_key, record, work_sessions)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (channel_id, conversation_key)
            DO UPDATE SET record = EXCLUDED.record, work_sessions = EXCLUDED.work_sessions, updated_at = now()
            "#,
        )
        .bind(channel_id)
        .bind(key)
        .bind(record)
        .bind(work_sessions)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Records of the conversations `session` is linked to, latest first.
    pub async fn channel_conversations_of_work(
        &self,
        channel_id: Uuid,
        session: &str,
    ) -> Result<Vec<serde_json::Value>> {
        Ok(sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT record FROM channel_conversations WHERE channel_id = $1 AND work_sessions @> ARRAY[$2]::text[] ORDER BY updated_at DESC LIMIT 20",
        )
        .bind(channel_id)
        .bind(session)
        .fetch_all(&self.pool)
        .await?)
    }
}
