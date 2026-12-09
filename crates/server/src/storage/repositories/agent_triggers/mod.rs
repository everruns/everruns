// PostgreSQL repository: Agent Trigger CRUD

pub(super) mod rows;
use rows::*;

use super::super::agent_trigger_deliveries::*;
use super::Database;
use crate::kernel_imports::{contracts::typed_id::AgentId, contracts::typed_id::TriggerId};
use anyhow::Result;
use everruns_server_macros::sql;
use uuid::Uuid;

const COLUMNS: &str = "id, org_id, agent_id, trigger_type, ingress_id, config, config_encrypted, enabled, durable_schedule_id, execution_harness_id, execution_owner_principal_id, execution_resolved_owner_user_id, execution_virtual_user_id, status, created_at, updated_at, archived_at, deleted_at, package_name";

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
            INSERT INTO agent_triggers (org_id, id, agent_id, trigger_type, ingress_id, config, config_encrypted, enabled, durable_schedule_id, execution_harness_id, execution_owner_principal_id, execution_resolved_owner_user_id, execution_virtual_user_id, status)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'active')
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
        .bind(input.execution_virtual_user_id)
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
            "SELECT {COLUMNS} FROM agent_triggers WHERE org_id = $1{status_sql}{agent_sql} ORDER BY created_at DESC"
        );
        let mut query =
            sqlx::query_as::<_, AgentTriggerRow>(sqlx::AssertSqlSafe(sql.as_str())).bind(org_id);
        if let Some(agent_id) = agent_id {
            query = query.bind(agent_id);
        }
        Ok(query.fetch_all(&self.pool).await?)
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
            INSERT INTO agent_trigger_deliveries (org_id, trigger_id, source, event_id, event_type, subject, status, reason, requested_by, source_version, sender_virtual_user_id, sender_association)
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
        .bind(input.sender_virtual_user_id)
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
        Ok(())
    }

    pub async fn scheduled_trigger_invocation(
        &self,
        task_id: Uuid,
        org_id: i64,
        trigger_id: TriggerId,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar("SELECT result FROM scheduled_trigger_invocations WHERE task_id = $1 AND org_id = $2 AND trigger_id = $3")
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
