// PostgreSQL repository: Agent Trigger CRUD

pub(super) mod rows;
use rows::*;

use super::super::agent_trigger_deliveries::*;
use super::Database;
use crate::kernel_imports::{contracts::typed_id::AgentId, contracts::typed_id::TriggerId};
use anyhow::Result;
use everruns_server_macros::sql;
use uuid::Uuid;

const COLUMNS: &str = "id, org_id, agent_id, trigger_type, ingress_id, config, config_encrypted, enabled, durable_schedule_id, execution_harness_id, execution_owner_principal_id, execution_resolved_owner_user_id, execution_actor_id, status, created_at, updated_at, archived_at, deleted_at, package_name, owner_actor_id";

impl Database {
    // ============================================
    // Agent Trigger CRUD
    // ============================================

    pub async fn create_agent_trigger(
        &self,
        input: CreateAgentTriggerRow,
    ) -> Result<AgentTriggerRow> {
        let row = sqlx::query_as::<_, AgentTriggerRow>(
            sql!(r#"
            INSERT INTO agent_triggers (org_id, id, agent_id, trigger_type, ingress_id, config, config_encrypted, enabled, durable_schedule_id, execution_harness_id, execution_owner_principal_id, execution_resolved_owner_user_id, execution_actor_id, status, owner_actor_id, package_name)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'active', $14, $15)
            RETURNING {AgentTriggerRow}
            "#),
        )
        .bind(input.org_id)
        .bind(input.id)
        .bind(input.agent_id)
        .bind(&input.trigger_type)
        .bind(&input.ingress_id)
        .bind(&input.config)
        .bind(&input.config_encrypted)
        .bind(input.enabled)
        .bind(input.durable_schedule_id)
        .bind(input.execution_harness_id)
        .bind(input.execution_owner_principal_id)
        .bind(input.execution_resolved_owner_user_id)
        .bind(input.execution_actor_id)
        .bind(input.owner_actor_id)
        .bind(&input.package_name)
        .fetch_one(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn get_agent_trigger_by_ingress_id_unscoped(
        &self,
        ingress_id: &str,
    ) -> Result<Option<AgentTriggerRow>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_triggers WHERE ingress_id = $1 AND status = 'active'"
        );
        Ok(
            sqlx::query_as::<_, AgentTriggerRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(ingress_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn get_agent_trigger(
        &self,
        org_id: i64,
        id: TriggerId,
    ) -> Result<Option<AgentTriggerRow>> {
        let sql = format!("SELECT {COLUMNS} FROM agent_triggers WHERE org_id = $1 AND id = $2");
        let row = sqlx::query_as::<_, AgentTriggerRow>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(org_id)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;

        Ok(row)
    }

    /// The agent's own triggers. People's schedules are theirs
    /// ([`Self::list_personal_schedules`]): an agent's settings, its package
    /// sync and its limits never see them.
    pub async fn list_agent_triggers(
        &self,
        org_id: i64,
        agent_id: Option<AgentId>,
        include_archived: bool,
    ) -> Result<Vec<AgentTriggerRow>> {
        let status_sql = if include_archived {
            " AND status != 'deleted'"
        } else {
            " AND status NOT IN ('archived', 'deleted')"
        };
        let agent_sql = if agent_id.is_some() {
            " AND agent_id = $2"
        } else {
            ""
        };
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_triggers WHERE org_id = $1 AND owner_actor_id IS NULL{status_sql}{agent_sql} ORDER BY created_at DESC"
        );
        let mut query =
            sqlx::query_as::<_, AgentTriggerRow>(sqlx::AssertSqlSafe(sql.as_str())).bind(org_id);
        if let Some(agent_id) = agent_id {
            query = query.bind(agent_id);
        }
        Ok(query.fetch_all(&self.pool).await?)
    }

    /// One person's own live schedules on an agent, oldest first.
    pub async fn list_personal_schedules(
        &self,
        org_id: i64,
        agent_id: AgentId,
        person: crate::kernel_imports::contracts::typed_id::ActorId,
    ) -> Result<Vec<AgentTriggerRow>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_triggers WHERE org_id = $1 AND agent_id = $2 AND owner_actor_id = $3 AND status = 'active' ORDER BY created_at, id"
        );
        Ok(
            sqlx::query_as::<_, AgentTriggerRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(org_id)
                .bind(agent_id)
                .bind(person)
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn update_agent_trigger(
        &self,
        org_id: i64,
        id: TriggerId,
        input: UpdateAgentTrigger,
    ) -> Result<Option<AgentTriggerRow>> {
        let row = sqlx::query_as::<_, AgentTriggerRow>(sql!(
            r#"
            UPDATE agent_triggers
            SET
                trigger_type = COALESCE($3, trigger_type),
                config = COALESCE($4, config),
                config_encrypted = COALESCE($5, config_encrypted),
                enabled = COALESCE($6, enabled),
                durable_schedule_id = CASE WHEN $7 THEN $8 ELSE durable_schedule_id END,
                status = COALESCE($9, status),
                updated_at = NOW()
            WHERE org_id = $1 AND id = $2
            RETURNING {AgentTriggerRow}
            "#
        ))
        .bind(org_id)
        .bind(id)
        .bind(&input.trigger_type)
        .bind(&input.config)
        .bind(&input.config_encrypted)
        .bind(input.enabled)
        .bind(input.durable_schedule_id.is_changed())
        .bind(input.durable_schedule_id.into_value())
        .bind(&input.status)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Bind (or clear) the durable schedule backing a trigger. Mirrors the
    /// app_channel durable-schedule binding update.
    pub async fn set_agent_trigger_durable_schedule_id(
        &self,
        org_id: i64,
        id: TriggerId,
        durable_schedule_id: Option<Uuid>,
    ) -> Result<Option<AgentTriggerRow>> {
        let row = sqlx::query_as::<_, AgentTriggerRow>(sql!(
            r#"
            UPDATE agent_triggers
            SET durable_schedule_id = $3, updated_at = NOW()
            WHERE org_id = $1 AND id = $2
            RETURNING {AgentTriggerRow}
            "#
        ))
        .bind(org_id)
        .bind(id)
        .bind(durable_schedule_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Name (or unname) a trigger within its agent's package. Fails on a name
    /// another live trigger of the same agent already has.
    pub async fn set_agent_trigger_package_name(
        &self,
        org_id: i64,
        id: TriggerId,
        package_name: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE agent_triggers
            SET package_name = $3, updated_at = NOW()
            WHERE org_id = $1 AND id = $2
            "#,
        )
        .bind(org_id)
        .bind(id)
        .bind(package_name)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_agent_trigger(&self, org_id: i64, id: TriggerId) -> Result<bool> {
        let result = sqlx::query(
            r#"
            UPDATE agent_triggers
            SET status = 'archived', archived_at = COALESCE(archived_at, NOW()), updated_at = NOW()
            WHERE org_id = $1 AND id = $2 AND status = 'active'
            "#,
        )
        .bind(org_id)
        .bind(id)
        .execute(&self.pool)
        .await?;

        Ok(result.rows_affected() > 0)
    }

    // ============================================
    // Agent trigger deliveries
    // ============================================

    /// Insert a delivery. A dispatched or filtered row claims its `event_id`;
    /// when another row already claimed it, nothing is inserted and `None` is
    /// returned so the caller can record the event as a duplicate.
    pub async fn record_agent_trigger_delivery(
        &self,
        input: CreateAgentTriggerDeliveryRow,
    ) -> Result<Option<AgentTriggerDeliveryRow>> {
        let row = sqlx::query_as::<_, AgentTriggerDeliveryRow>(
            sql!(r#"
            INSERT INTO agent_trigger_deliveries (org_id, trigger_id, source, event_id, event_type, subject, status, reason, requested_by, source_version, sender_actor_id, sender_association)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 1, $10, $11)
            ON CONFLICT (trigger_id, event_id)
                WHERE event_id IS NOT NULL AND status IN ('dispatched', 'filtered')
                DO NOTHING
            RETURNING {AgentTriggerDeliveryRow}
            "#),
        )
        .bind(input.org_id)
        .bind(input.trigger_id)
        .bind(&input.source)
        .bind(&input.event_id)
        .bind(&input.event_type)
        .bind(&input.subject)
        .bind(&input.status)
        .bind(&input.reason)
        .bind(input.requested_by)
        .bind(input.sender_actor_id)
        .bind(&input.sender_association)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Deliveries of a trigger with one of `statuses` since `since`. The
    /// event-trigger limits read it on every event (hourly ceiling, pause).
    pub async fn count_agent_trigger_deliveries_since(
        &self,
        trigger_id: TriggerId,
        statuses: &[&str],
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<i64> {
        let statuses: Vec<&str> = statuses.to_vec();
        Ok(sqlx::query_scalar(
            r#"
            SELECT COUNT(*) FROM agent_trigger_deliveries
            WHERE trigger_id = $1 AND status = ANY($2::TEXT[]) AND created_at >= $3
            "#,
        )
        .bind(trigger_id)
        .bind(&statuses)
        .bind(since)
        .fetch_one(&self.pool)
        .await?)
    }

    /// When the trigger last dispatched a run for `subject`, if it ever did.
    pub async fn last_agent_trigger_dispatch_for_subject(
        &self,
        trigger_id: TriggerId,
        subject: &str,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
        Ok(sqlx::query_scalar(
            r#"
            SELECT MAX(created_at) FROM agent_trigger_deliveries
            WHERE trigger_id = $1 AND subject = $2 AND status = 'dispatched'
            "#,
        )
        .bind(trigger_id)
        .bind(subject)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn finish_agent_trigger_delivery(
        &self,
        id: Uuid,
        status: &str,
        reason: Option<&str>,
        session_id: Option<Uuid>,
        input_message_id: Option<Uuid>,
    ) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE agent_trigger_deliveries
            SET status = $2, reason = $3, session_id = COALESCE($4, session_id), input_message_id = COALESCE($5, input_message_id)
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(status)
        .bind(reason)
        .bind(session_id)
        .bind(input_message_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_agent_trigger_deliveries(
        &self,
        org_id: i64,
        trigger_id: TriggerId,
        limit: i64,
    ) -> Result<Vec<AgentTriggerDeliveryRow>> {
        Ok(sqlx::query_as::<_, AgentTriggerDeliveryRow>(sql!(
            r#"
            SELECT {AgentTriggerDeliveryRow}
            FROM agent_trigger_deliveries
            WHERE org_id = $1 AND trigger_id = $2
            ORDER BY created_at DESC, id DESC
            LIMIT $3
            "#
        ))
        .bind(org_id)
        .bind(trigger_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Keep only the newest `keep` deliveries of a trigger.
    pub async fn prune_agent_trigger_deliveries(
        &self,
        trigger_id: TriggerId,
        keep: i64,
    ) -> Result<u64> {
        let result = sqlx::query(
            r#"
            DELETE FROM agent_trigger_deliveries
            WHERE trigger_id = $1 AND id IN (
                SELECT id FROM agent_trigger_deliveries
                WHERE trigger_id = $1
                ORDER BY created_at DESC, id DESC
                OFFSET $2
            )
            "#,
        )
        .bind(trigger_id)
        .bind(keep)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Retain the configured number of days, independently of page size.
    pub async fn prune_agent_trigger_delivery_history(
        &self,
        trigger_id: TriggerId,
        retention_days: i64,
    ) -> Result<u64> {
        let result = sqlx::query(
            r#"
            DELETE FROM agent_trigger_deliveries
            WHERE trigger_id = $1 AND created_at < NOW() - make_interval(days => $2::int)
            "#,
        )
        .bind(trigger_id)
        .bind(retention_days as i32)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Last value recorded for a trigger's `changes_only` path and subject.
    pub async fn get_agent_trigger_subject_value(
        &self,
        trigger_id: TriggerId,
        path: &str,
        subject: &str,
    ) -> Result<Option<serde_json::Value>> {
        let value: Option<(serde_json::Value,)> = sqlx::query_as(
            r#"
            SELECT value FROM agent_trigger_subject_values
            WHERE trigger_id = $1 AND path = $2 AND subject = $3
            "#,
        )
        .bind(trigger_id)
        .bind(path)
        .bind(subject)
        .fetch_optional(&self.pool)
        .await?;
        Ok(value.map(|(value,)| value))
    }

    /// Record the latest value for a trigger's `changes_only` path and subject.
    pub async fn set_agent_trigger_subject_value(
        &self,
        trigger_id: TriggerId,
        path: &str,
        subject: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO agent_trigger_subject_values (trigger_id, path, subject, value)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (trigger_id, path, subject)
                DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()
            "#,
        )
        .bind(trigger_id)
        .bind(path)
        .bind(subject)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Forget a recorded value, so the next event for the subject only records.
    pub async fn delete_agent_trigger_subject_value(
        &self,
        trigger_id: TriggerId,
        path: &str,
        subject: &str,
    ) -> Result<()> {
        sqlx::query(
            r#"
            DELETE FROM agent_trigger_subject_values
            WHERE trigger_id = $1 AND path = $2 AND subject = $3
            "#,
        )
        .bind(trigger_id)
        .bind(path)
        .bind(subject)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Keep only the `keep` most recently updated values of a trigger.
    pub async fn prune_agent_trigger_subject_values(
        &self,
        trigger_id: TriggerId,
        keep: i64,
    ) -> Result<u64> {
        let result = sqlx::query(
            r#"
            DELETE FROM agent_trigger_subject_values
            WHERE trigger_id = $1 AND (path, subject) IN (
                SELECT path, subject FROM agent_trigger_subject_values
                WHERE trigger_id = $1
                ORDER BY updated_at DESC, path, subject
                OFFSET $2
            )
            "#,
        )
        .bind(trigger_id)
        .bind(keep)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }
}

impl Database {
    pub async fn lock_scheduled_trigger_invocation(&self, task_id: Uuid) -> Result<()> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "scheduled invocation requires a transaction"
        );
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("scheduled-trigger:{task_id}"))
            .execute(&self.pool)
            .await?;
        // The channel outbox serializes on this row without taking the advisory
        // lock. Failure accounting must wait for its atomic completion too.
        // Always acquire advisory then row; handoff never reverses that order.
        sqlx::query(
            "SELECT task_id FROM scheduled_trigger_invocations WHERE task_id=$1 FOR UPDATE",
        )
        .bind(task_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn scheduled_trigger_invocation(
        &self,
        task_id: Uuid,
        org_id: i64,
        trigger_id: TriggerId,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar("SELECT result FROM scheduled_trigger_invocations WHERE task_id = $1 AND org_id = $2 AND trigger_id = $3 AND result ? 'session_id'")
            .bind(task_id).bind(org_id).bind(trigger_id).fetch_optional(&self.pool).await?)
    }

    pub async fn record_scheduled_trigger_invocation(
        &self,
        task_id: Uuid,
        org_id: i64,
        trigger_id: TriggerId,
        result: serde_json::Value,
    ) -> Result<()> {
        sqlx::query("INSERT INTO scheduled_trigger_invocations (task_id, org_id, trigger_id, result) VALUES ($1, $2, $3, $4)")
            .bind(task_id).bind(org_id).bind(trigger_id).bind(result).execute(&self.pool).await?;
        Ok(())
    }
}

impl Database {
    pub async fn scheduled_trigger_task_matches(
        &self,
        task_id: Uuid,
        org_id: i64,
        agent_id: &str,
        trigger_id: &str,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM durable_task_queue WHERE id = $1 AND activity_type = 'invoke_agent_trigger' AND input->>'org_id' = $2 AND input->>'agent_id' = $3 AND input->>'trigger_id' = $4)")
            .bind(task_id).bind(org_id.to_string()).bind(agent_id).bind(trigger_id)
            .fetch_one(&self.pool).await?)
    }
}

impl Database {
    pub async fn agent_trigger_delivery_history(
        &self,
        org: i64,
        trigger: TriggerId,
        limit: i64,
        from: Option<chrono::DateTime<chrono::Utc>>,
        to: Option<chrono::DateTime<chrono::Utc>>,
        before: Option<Uuid>,
    ) -> Result<Vec<AgentTriggerDeliveryRow>> {
        Ok(sqlx::query_as::<_, AgentTriggerDeliveryRow>(sql!(r#"
            SELECT {AgentTriggerDeliveryRow} FROM agent_trigger_deliveries
            WHERE org_id=$1 AND trigger_id=$2
              AND ($3::timestamptz IS NULL OR created_at >= $3)
              AND ($4::timestamptz IS NULL OR created_at < $4)
              AND ($5::uuid IS NULL OR (created_at,id) < (
                SELECT created_at,id FROM agent_trigger_deliveries WHERE id=$5 AND org_id=$1 AND trigger_id=$2))
            ORDER BY created_at DESC,id DESC LIMIT $6
        "#)).bind(org).bind(trigger).bind(from).bind(to).bind(before).bind(limit)
        .fetch_all(&self.pool).await?)
    }
}

impl Database {
    pub async fn record_manual_trigger_run(
        &self,
        org: i64,
        trigger: TriggerId,
        execution: Uuid,
        requester: Option<Uuid>,
        revision: chrono::DateTime<chrono::Utc>,
        configuration: &serde_json::Value,
    ) -> Result<()> {
        sqlx::query("INSERT INTO agent_trigger_run_evidence (execution_id,org_id,trigger_id,requested_by,source,trigger_revision,configuration) VALUES ($1,$2,$3,$4,'manual',$5,$6)")
            .bind(execution).bind(org).bind(trigger).bind(requester).bind(revision).bind(configuration).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn record_scheduled_trigger_run(
        &self,
        org: i64,
        trigger: TriggerId,
        task: Uuid,
    ) -> Result<()> {
        sqlx::query("INSERT INTO agent_trigger_run_evidence (execution_id,org_id,trigger_id,source,trigger_revision,configuration) SELECT e.id,t.org_id,t.id,'schedule',t.updated_at,jsonb_build_object('trigger_type',t.trigger_type,'cron_expression',t.config->'cron_expression','timezone',t.config->'timezone','session_mode',t.config->'session_mode') FROM durable_schedule_executions e JOIN agent_triggers t ON t.durable_schedule_id=e.schedule_id WHERE t.org_id=$1 AND t.id=$2 AND e.task_id=$3 ON CONFLICT DO NOTHING")
            .bind(org).bind(trigger).bind(task).execute(&self.pool).await?;
        Ok(())
    }
}

impl Database {
    pub async fn finish_manual_trigger_run(
        &self,
        org: i64,
        trigger: TriggerId,
        execution: Uuid,
        input: Option<Uuid>,
    ) -> Result<()> {
        sqlx::query("UPDATE agent_trigger_run_evidence SET input_message_id=$4 WHERE org_id=$1 AND trigger_id=$2 AND execution_id=$3")
            .bind(org).bind(trigger).bind(execution).bind(input).execute(&self.pool).await?;
        Ok(())
    }
}

impl Database {
    /// A durable channel occurrence has frozen intent but is not yet admitted.
    pub(crate) async fn scheduled_channel_preparation(
        &self,
        task: Uuid,
        org: i64,
        trigger: TriggerId,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar("SELECT result->'_channel_dispatch' FROM scheduled_trigger_invocations WHERE task_id=$1 AND org_id=$2 AND trigger_id=$3 AND result ? '_channel_dispatch'")
            .bind(task).bind(org).bind(trigger).fetch_optional(&self.pool).await?)
    }

    pub(crate) async fn update_scheduled_channel_preparation(
        &self,
        task: Uuid,
        preparation: serde_json::Value,
    ) -> Result<()> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "channel preparation requires a transaction"
        );
        let changed = sqlx::query("UPDATE scheduled_trigger_invocations SET result=jsonb_build_object('_channel_dispatch',$2::jsonb) WHERE task_id=$1 AND NOT result ? 'session_id'")
            .bind(task).bind(preparation).execute(&self.pool).await?;
        anyhow::ensure!(
            changed.rows_affected() == 1,
            "channel preparation already completed or disappeared"
        );
        Ok(())
    }

    /// Lock a producer receipt before handing its reply to the channel outbox.
    /// None is an ordinary input; Some(true) is an already committed handoff.
    pub(crate) async fn lock_scheduled_channel_handoff(
        &self,
        message: everruns_contracts::typed_id::MessageId,
        session: everruns_contracts::typed_id::SessionId,
        channel: Uuid,
    ) -> Result<Option<bool>> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "channel handoff requires a transaction"
        );
        let row: Option<(i64, Uuid, serde_json::Value)> = sqlx::query_as("SELECT org_id,trigger_id,result FROM scheduled_trigger_invocations WHERE task_id=$1 FOR UPDATE")
            .bind(message.uuid()).fetch_optional(&self.pool).await?;
        let Some((org, trigger, receipt)) = row else {
            return Ok(None);
        };
        let Some(prepared) = receipt.get("_channel_dispatch") else {
            return Ok(None);
        };
        // THREAT[TM-TENANT]: an occurrence cannot hand another input or a
        // session/channel in a different tenant to the provider.
        anyhow::ensure!(
            prepared["message_id"].as_str() == Some(message.to_string().as_str())
                && prepared["channel_internal_id"].as_str() == Some(channel.to_string().as_str())
                && prepared["result"]["session_id"].as_str() == Some(session.to_string().as_str())
                && prepared["result"]["input_message_id"].as_str()
                    == Some(message.to_string().as_str()),
            "scheduled channel handoff identity mismatch"
        );
        let owns: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_triggers t JOIN agents a ON a.id=t.agent_id JOIN agent_channels c ON c.agent_id=a.id JOIN sessions s ON s.org_id=a.org_id JOIN channel_bindings b ON b.channel_id=c.id AND b.session_id=s.id WHERE t.id=$1 AND a.org_id=$2 AND c.id=$3 AND s.id=$4 AND s.deleted_at IS NULL)")
            .bind(trigger).bind(org).bind(channel).bind(session.uuid()).fetch_one(&self.pool).await?;
        anyhow::ensure!(
            owns,
            "scheduled channel handoff no longer belongs to its binding"
        );
        Ok(Some(receipt.get("session_id").is_some()))
    }

    /// Receipt, successful delivery audit and input evidence share the outbox
    /// transaction. A failed audit cannot happen after host delivery starts.
    pub(crate) async fn finish_scheduled_channel_handoff(
        &self,
        message: everruns_contracts::typed_id::MessageId,
        session: everruns_contracts::typed_id::SessionId,
    ) -> Result<()> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "channel handoff requires a transaction"
        );
        let row: Option<(i64, Uuid)> = sqlx::query_as("UPDATE scheduled_trigger_invocations SET result=result||(result#>'{_channel_dispatch,result}') WHERE task_id=$1 AND NOT result ? 'session_id' AND jsonb_typeof(result#>'{_channel_dispatch,result}')='object' RETURNING org_id,trigger_id")
            .bind(message.uuid()).fetch_optional(&self.pool).await?;
        let (org, trigger) =
            row.ok_or_else(|| anyhow::anyhow!("scheduled channel receipt was not finalized"))?;
        let delivery = self
            .record_agent_trigger_delivery(CreateAgentTriggerDeliveryRow {
                org_id: org,
                requested_by: None,
                trigger_id: TriggerId::from_uuid(trigger),
                source: "schedule".into(),
                event_id: None,
                event_type: None,
                subject: None,
                status: "dispatched".into(),
                reason: None,
                sender_actor_id: None,
                sender_association: None,
            })
            .await?
            .ok_or_else(|| anyhow::anyhow!("scheduled channel delivery audit was not retained"))?;
        self.finish_agent_trigger_delivery(
            delivery.id,
            "dispatched",
            None,
            Some(session.uuid()),
            Some(message.uuid()),
        )
        .await?;
        sqlx::query("UPDATE agent_trigger_run_evidence r SET input_message_id=$2 FROM durable_schedule_executions e WHERE r.execution_id=e.id AND e.task_id=$1")
            .bind(message.uuid()).bind(message.uuid()).execute(&self.pool).await?;
        Ok(())
    }
}

/// Wake checks (`domains::agent_triggers::wake_check`).
impl Database {
    /// Keep what a check decided about `input`; the first result stands.
    pub async fn record_wake_check_result(
        &self,
        org_id: i64,
        input: everruns_contracts::typed_id::MessageId,
        session: everruns_contracts::typed_id::SessionId,
        result: &serde_json::Value,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO wake_check_results (org_id, input_message_id, session_id, result)
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(org_id)
        .bind(input.uuid())
        .bind(session.uuid())
        .bind(result)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// What the checks of these messages decided, without script output.
    pub async fn wake_check_results(
        &self,
        org_id: i64,
        inputs: &[Uuid],
    ) -> Result<std::collections::HashMap<Uuid, serde_json::Value>> {
        let rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(
            "SELECT input_message_id, result - 'output' FROM wake_check_results
             WHERE org_id = $1 AND input_message_id = ANY($2)",
        )
        .bind(org_id)
        .bind(inputs)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// Hold a delivery's rendered message until its check decided.
    pub async fn hold_trigger_hand_off(&self, delivery: Uuid, text: &str) -> Result<()> {
        sqlx::query("UPDATE agent_trigger_deliveries SET hand_off_text = $2 WHERE id = $1")
            .bind(delivery)
            .bind(text)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Claim held messages whose check decided, or did not for
    /// `patience_minutes`. The claim is a short lease, so an instance that
    /// dies while posting hands the message to another.
    pub async fn claim_trigger_hand_offs(
        &self,
        limit: i64,
        patience_minutes: i32,
    ) -> Result<Vec<PendingHandOffRow>> {
        Ok(sqlx::query_as(
            "WITH due AS (
                 SELECT d.id, r.result
                   FROM agent_trigger_deliveries d
                   LEFT JOIN wake_check_results r
                     ON r.org_id = d.org_id AND r.input_message_id = d.input_message_id
                  WHERE d.hand_off_text IS NOT NULL
                    AND (d.hand_off_claimed_at IS NULL
                         OR d.hand_off_claimed_at < NOW() - INTERVAL '2 minutes')
                    AND (r.input_message_id IS NOT NULL
                         OR d.created_at < NOW() - make_interval(mins => $2))
                  ORDER BY d.created_at
                  LIMIT $1
                  FOR UPDATE OF d SKIP LOCKED
             )
             UPDATE agent_trigger_deliveries d SET hand_off_claimed_at = NOW()
               FROM due WHERE d.id = due.id
             RETURNING d.id, d.org_id, d.trigger_id, d.created_at, d.hand_off_text AS text,
                       due.result",
        )
        .bind(limit)
        .bind(patience_minutes)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The held message was posted, dropped or given up.
    pub async fn end_trigger_hand_off(&self, delivery: Uuid) -> Result<()> {
        sqlx::query("UPDATE agent_trigger_deliveries SET hand_off_text = NULL WHERE id = $1")
            .bind(delivery)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
