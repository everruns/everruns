//! Implementation of [`crate::Schedules`].

use super::*;

impl PostgresWorkflowEventStore {
    /// Whether the task this schedule last dispatched is still pending.
    ///
    /// Decision: find the task id first, through the partial index
    /// `idx_durable_schedule_executions_dispatched` (`task_id IS NOT NULL`), then
    /// look the task up by key. While a task stays pending, every tick records a
    /// skipped execution without a task; walking past those through the plain
    /// (schedule_id, created_at) index grew with every tick, and in prod it was
    /// the single largest load on the database (~730k buffers per call).
    #[doc(hidden)] // Public only so the plan test can EXPLAIN the same SQL.
    pub const LAST_DISPATCHED_TASK_PENDING: &'static str = r#"
    SELECT t.status = 'pending'
    FROM durable_task_queue t
    WHERE t.id = (
        SELECT e.task_id
        FROM durable_schedule_executions e
        WHERE e.schedule_id = $1 AND e.task_id IS NOT NULL
        ORDER BY e.created_at DESC
        LIMIT 1
    )
"#;

    /// How many of the schedule's last `$2` dispatched tasks a worker is
    /// still running.
    ///
    /// Decision (2026-12-20): an activity schedule's `max_concurrent` counts
    /// the tasks it enqueued that are claimed, not `running` execution rows.
    /// Atomic dispatch records every activity occurrence as completed or
    /// skipped, so a `running` row on an activity schedule is a leftover of
    /// the pre-dispatch path that will never finish. Three such rows from
    /// 2026-10-29 skipped `agent-source-sync` every tick for seven weeks, and
    /// five other cluster jobs the same way. Same index walk as
    /// [`Self::LAST_DISPATCHED_TASK_PENDING`]: only the last `$2` dispatches
    /// can hold a claim the limit cares about.
    #[doc(hidden)]
    pub const DISPATCHED_TASKS_IN_FLIGHT: &'static str = r#"
    SELECT COUNT(*)
    FROM durable_task_queue t
    WHERE t.status = 'claimed' AND t.id IN (
        SELECT e.task_id
        FROM durable_schedule_executions e
        WHERE e.schedule_id = $1 AND e.task_id IS NOT NULL
        ORDER BY e.created_at DESC
        LIMIT $2
    )
"#;
}

#[async_trait]
impl Schedules for PostgresWorkflowEventStore {
    fn schedule_transaction_pool(&self) -> Option<PgPool> {
        Some(self.pool.clone())
    }
    #[instrument(skip(self, schedule))]
    async fn create_schedule(&self, schedule: CreateScheduleRow) -> Result<Uuid, StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        let id = Uuid::now_v7();

        sqlx::query(
            r#"
            INSERT INTO durable_schedules (
                id, name, description, cron_expression, timezone,
                target_type, target_name, target_input, enabled,
                max_concurrent, catch_up_missed, max_catch_up, retry_policy,
                next_trigger_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            "#,
        )
        .bind(id)
        .bind(&schedule.name)
        .bind(&schedule.description)
        .bind(&schedule.cron_expression)
        .bind(&schedule.timezone)
        .bind(schedule.target_type.to_string())
        .bind(&schedule.target_name)
        .bind(&schedule.target_input)
        .bind(schedule.enabled)
        .bind(schedule.max_concurrent.map(|v| v as i32))
        .bind(schedule.catch_up_missed)
        .bind(schedule.max_catch_up.map(|v| v as i32))
        .bind(&schedule.retry_policy)
        .bind(schedule.next_trigger_at)
        .execute(&mut *connection)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to create schedule");
            StoreError::Database(e.to_string())
        })?;

        debug!(%id, name = %schedule.name, "created schedule");
        Ok(id)
    }

    #[instrument(skip(self))]
    async fn get_schedule(&self, id: Uuid) -> Result<ScheduleRow, StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        let row = sqlx::query(
            r#"
            SELECT id, name, description, cron_expression, timezone,
                   target_type, target_name, target_input, enabled,
                   max_concurrent, catch_up_missed, max_catch_up, retry_policy,
                   last_triggered_at, next_trigger_at, claimed_by, claimed_at,
                   created_at, updated_at
            FROM durable_schedules
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to get schedule");
            StoreError::Database(e.to_string())
        })?
        .ok_or(StoreError::ScheduleNotFound(id))?;

        parse_schedule_row(row)
    }

    #[instrument(skip(self))]
    async fn list_schedules(
        &self,
        filter: ScheduleFilter,
        pagination: Pagination,
    ) -> Result<Vec<ScheduleRow>, StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        let rows = sqlx::query(
            r#"
            SELECT id, name, description, cron_expression, timezone,
                   target_type, target_name, target_input, enabled,
                   max_concurrent, catch_up_missed, max_catch_up, retry_policy,
                   last_triggered_at, next_trigger_at, claimed_by, claimed_at,
                   created_at, updated_at
            FROM durable_schedules
            WHERE ($1::boolean IS NULL OR enabled = $1)
              AND ($2::text IS NULL OR target_type = $2)
            ORDER BY created_at DESC
            OFFSET $3 LIMIT $4
            "#,
        )
        .bind(filter.enabled)
        .bind(
            filter
                .target_type
                .map(|t: ScheduleTargetType| t.to_string()),
        )
        .bind(pagination.offset as i64)
        .bind(pagination.limit as i64)
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to list schedules");
            StoreError::Database(e.to_string())
        })?;

        rows.into_iter().map(parse_schedule_row).collect()
    }

    #[instrument(skip(self))]
    async fn count_schedules(&self, filter: ScheduleFilter) -> Result<u64, StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        let row = sqlx::query(
            r#"
            SELECT COUNT(*) as count
            FROM durable_schedules
            WHERE ($1::boolean IS NULL OR enabled = $1)
              AND ($2::text IS NULL OR target_type = $2)
            "#,
        )
        .bind(filter.enabled)
        .bind(
            filter
                .target_type
                .map(|t: ScheduleTargetType| t.to_string()),
        )
        .fetch_one(&mut *connection)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to count schedules");
            StoreError::Database(e.to_string())
        })?;

        let count: i64 = row.get("count");
        Ok(count as u64)
    }

    #[instrument(skip(self, update))]
    async fn update_schedule(&self, id: Uuid, update: UpdateSchedule) -> Result<(), StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        // Build dynamic update query
        let result = sqlx::query(
            r#"
            UPDATE durable_schedules
            SET name = COALESCE($2, name),
                description = CASE WHEN $3 THEN $4 ELSE description END,
                cron_expression = COALESCE($5, cron_expression),
                timezone = COALESCE($6, timezone),
                target_type = COALESCE($7, target_type),
                target_name = COALESCE($8, target_name),
                target_input = COALESCE($9, target_input),
                enabled = COALESCE($10, enabled),
                max_concurrent = CASE WHEN $11 THEN $12 ELSE max_concurrent END,
                catch_up_missed = COALESCE($13, catch_up_missed),
                max_catch_up = CASE WHEN $14 THEN $15 ELSE max_catch_up END,
                retry_policy = CASE WHEN $16 THEN $17 ELSE retry_policy END,
                next_trigger_at = CASE WHEN $18 THEN $19 ELSE next_trigger_at END,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(update.name)
        .bind(update.description.is_changed())
        .bind(update.description.into_value())
        .bind(update.cron_expression)
        .bind(update.timezone)
        .bind(
            update
                .target_type
                .map(|t: ScheduleTargetType| t.to_string()),
        )
        .bind(update.target_name)
        .bind(update.target_input)
        .bind(update.enabled)
        .bind(update.max_concurrent.is_changed())
        .bind(update.max_concurrent.into_value().map(|v| v as i32))
        .bind(update.catch_up_missed)
        .bind(update.max_catch_up.is_changed())
        .bind(update.max_catch_up.into_value().map(|v| v as i32))
        .bind(update.retry_policy.is_changed())
        .bind(update.retry_policy.into_value())
        .bind(update.next_trigger_at.is_changed())
        .bind(update.next_trigger_at.into_value())
        .execute(&mut *connection)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to update schedule");
            StoreError::Database(e.to_string())
        })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleNotFound(id));
        }

        debug!(%id, "updated schedule");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn delete_schedule(&self, id: Uuid) -> Result<(), StoreError> {
        let mut connection = crate::schedule_transaction::connection(&self.pool)
            .await
            .map_err(|error| StoreError::Database(error.to_string()))?;
        let result = sqlx::query("DELETE FROM durable_schedules WHERE id = $1")
            .bind(id)
            .execute(&mut *connection)
            .await
            .map_err(|e| {
                error!(error = %e.with_causes(), "Failed to delete schedule");
                StoreError::Database(e.to_string())
            })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleNotFound(id));
        }

        debug!(%id, "deleted schedule");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn claim_due_schedules(
        &self,
        scheduler_id: &str,
        limit: u32,
    ) -> Result<Vec<ScheduleRow>, StoreError> {
        // Claim due schedules ordered by next_trigger_at
        let rows = sqlx::query(
            r#"
            WITH due_schedules AS (
                SELECT id
                FROM durable_schedules
                WHERE enabled = true
                  AND next_trigger_at <= NOW()
                  AND (claimed_by IS NULL OR claimed_at < NOW() - INTERVAL '30 seconds')
                ORDER BY next_trigger_at
                FOR UPDATE SKIP LOCKED
                LIMIT $2
            )
            UPDATE durable_schedules s
            SET claimed_by = $1, claimed_at = NOW()
            FROM due_schedules d
            WHERE s.id = d.id
            RETURNING s.id, s.name, s.description, s.cron_expression, s.timezone,
                      s.target_type, s.target_name, s.target_input, s.enabled,
                      s.max_concurrent, s.catch_up_missed, s.max_catch_up, s.retry_policy,
                      s.last_triggered_at, s.next_trigger_at, s.claimed_by, s.claimed_at,
                      s.created_at, s.updated_at
            "#,
        )
        .bind(scheduler_id)
        .bind(limit as i32)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| store_failure("durable.schedules.claim", "claim due schedules failed", e))?;

        let schedules: Result<Vec<_>, _> = rows.into_iter().map(parse_schedule_row).collect();
        let schedules = schedules?;

        debug!(
            count = schedules.len(),
            scheduler_id, "claimed due schedules"
        );
        Ok(schedules)
    }

    async fn dispatch_scheduled_activity(
        &self,
        schedule_id: Uuid,
        scheduled_at: DateTime<Utc>,
        next: DateTime<Utc>,
        task: TaskDefinition,
    ) -> Result<Option<Uuid>, StoreError> {
        let db_error = |e: sqlx::Error| StoreError::Database(e.to_string());
        let mut tx = begin_transaction(&self.pool).await.map_err(db_error)?;
        let row = sqlx::query(
            r#"SELECT enabled, next_trigger_at, max_concurrent
               FROM durable_schedules WHERE id = $1 FOR UPDATE"#,
        )
        .bind(schedule_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?
        .ok_or(StoreError::ScheduleNotFound(schedule_id))?;
        if !row.get::<bool, _>("enabled")
            || row.get::<Option<DateTime<Utc>>, _>("next_trigger_at") != Some(scheduled_at)
        {
            return Ok(None);
        }
        let max_concurrent = row.get::<Option<i32>, _>("max_concurrent");
        let running: i64 = match max_concurrent {
            Some(max) => sqlx::query_scalar(Self::DISPATCHED_TASKS_IN_FLIGHT)
                .bind(schedule_id)
                .bind(i64::from(max.max(0)))
                .fetch_one(&mut *tx)
                .await
                .map_err(db_error)?,
            None => 0,
        };
        let pending: Option<bool> = sqlx::query_scalar(Self::LAST_DISPATCHED_TASK_PENDING)
            .bind(schedule_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
        let reason = if max_concurrent.is_some_and(|max| running >= i64::from(max)) {
            Some("max_concurrent limit reached")
        } else if pending.unwrap_or(false) {
            Some("previous task still pending")
        } else {
            None
        };
        let task_id = if reason.is_none() {
            Some(self.enqueue_task_on(&mut tx, task).await?)
        } else {
            None
        };
        sqlx::query(
            r#"INSERT INTO durable_schedule_executions
               (id, schedule_id, scheduled_at, status, task_id, error, completed_at, duration_ms)
               VALUES ($1, $2, $3, $4, $5, $6, NOW(), 0)"#,
        )
        .bind(Uuid::now_v7())
        .bind(schedule_id)
        .bind(scheduled_at)
        .bind(if reason.is_some() {
            "skipped"
        } else {
            "completed"
        })
        .bind(task_id)
        .bind(reason)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        sqlx::query(
            r#"UPDATE durable_schedules
               SET next_trigger_at = $2, last_triggered_at = NOW(),
                   claimed_by = NULL, claimed_at = NULL, updated_at = NOW()
               WHERE id = $1"#,
        )
        .bind(schedule_id)
        .bind(next)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        #[cfg(feature = "failpoints")]
        fail_point!("postgres_schedule_dispatch_before_commit", |_| {
            Err(StoreError::Database(
                "injected: before schedule dispatch commit".into(),
            ))
        });
        crate::commit_transaction(tx).await.map_err(db_error)?;
        Ok(task_id)
    }

    #[instrument(skip(self))]
    async fn update_next_trigger(
        &self,
        id: Uuid,
        next: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            r#"
            UPDATE durable_schedules
            SET next_trigger_at = $2,
                last_triggered_at = NOW(),
                claimed_by = NULL,
                claimed_at = NULL,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(next)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to update next trigger");
            StoreError::Database(e.to_string())
        })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleNotFound(id));
        }

        debug!(%id, %next, "updated next trigger");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn skip_schedule_trigger(&self, id: Uuid) -> Result<(), StoreError> {
        sqlx::query(
            r#"
            UPDATE durable_schedules
            SET claimed_by = NULL, claimed_at = NULL
            WHERE id = $1
            "#,
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to skip schedule trigger");
            StoreError::Database(e.to_string())
        })?;

        debug!(%id, "skipped schedule trigger");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn release_schedule(&self, id: Uuid) -> Result<(), StoreError> {
        self.skip_schedule_trigger(id).await
    }

    #[instrument(skip(self))]
    async fn create_schedule_execution(
        &self,
        schedule_id: Uuid,
        scheduled_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Uuid, StoreError> {
        let id = Uuid::now_v7();

        sqlx::query(
            r#"
            INSERT INTO durable_schedule_executions (id, schedule_id, scheduled_at, status)
            VALUES ($1, $2, $3, 'running')
            "#,
        )
        .bind(id)
        .bind(schedule_id)
        .bind(scheduled_at)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to create schedule execution");
            StoreError::Database(e.to_string())
        })?;

        debug!(%id, %schedule_id, "created schedule execution");
        Ok(id)
    }

    #[instrument(skip(self))]
    async fn get_schedule_execution(&self, id: Uuid) -> Result<ScheduleExecutionRow, StoreError> {
        let row = sqlx::query(
            r#"
            SELECT id, schedule_id, scheduled_at, started_at, completed_at,
                   status, workflow_id, task_id, error, duration_ms, created_at
            FROM durable_schedule_executions
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to get schedule execution");
            StoreError::Database(e.to_string())
        })?
        .ok_or(StoreError::ScheduleExecutionNotFound(id))?;

        parse_schedule_execution_row(row)
    }

    #[instrument(skip(self))]
    async fn complete_schedule_execution(
        &self,
        execution_id: Uuid,
        target_id: Uuid,
        is_workflow: bool,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            r#"
            UPDATE durable_schedule_executions
            SET status = 'completed',
                completed_at = NOW(),
                duration_ms = EXTRACT(MILLISECONDS FROM (NOW() - started_at))::int,
                workflow_id = CASE WHEN $2 THEN $3 ELSE workflow_id END,
                task_id = CASE WHEN NOT $2 THEN $3 ELSE task_id END
            WHERE id = $1
            "#,
        )
        .bind(execution_id)
        .bind(is_workflow)
        .bind(target_id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to complete schedule execution");
            StoreError::Database(e.to_string())
        })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleExecutionNotFound(execution_id));
        }

        debug!(%execution_id, "completed schedule execution");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn fail_schedule_execution(
        &self,
        execution_id: Uuid,
        error: &str,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            r#"
            UPDATE durable_schedule_executions
            SET status = 'failed',
                completed_at = NOW(),
                duration_ms = EXTRACT(MILLISECONDS FROM (NOW() - started_at))::int,
                error = $2
            WHERE id = $1
            "#,
        )
        .bind(execution_id)
        .bind(error)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to fail schedule execution");
            StoreError::Database(e.to_string())
        })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleExecutionNotFound(execution_id));
        }

        debug!(%execution_id, "failed schedule execution");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn skip_schedule_execution(
        &self,
        execution_id: Uuid,
        reason: &str,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            r#"
            UPDATE durable_schedule_executions
            SET status = 'skipped',
                completed_at = NOW(),
                duration_ms = EXTRACT(MILLISECONDS FROM (NOW() - started_at))::int,
                error = $2
            WHERE id = $1
            "#,
        )
        .bind(execution_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to skip schedule execution");
            StoreError::Database(e.to_string())
        })?;

        if result.rows_affected() == 0 {
            return Err(StoreError::ScheduleExecutionNotFound(execution_id));
        }

        debug!(%execution_id, "skipped schedule execution");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn list_schedule_executions(
        &self,
        filter: ScheduleExecutionFilter,
        pagination: Pagination,
    ) -> Result<Vec<ScheduleExecutionRow>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT id, schedule_id, scheduled_at, started_at, completed_at,
                   status, workflow_id, task_id, error, duration_ms, created_at
            FROM durable_schedule_executions
            WHERE ($1::uuid IS NULL OR schedule_id = $1)
              AND ($2::text IS NULL OR status = $2)
            ORDER BY created_at DESC
            OFFSET $3 LIMIT $4
            "#,
        )
        .bind(filter.schedule_id)
        .bind(
            filter
                .status
                .map(|s: ScheduleExecutionStatus| s.to_string()),
        )
        .bind(pagination.offset as i64)
        .bind(pagination.limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to list schedule executions");
            StoreError::Database(e.to_string())
        })?;

        rows.into_iter().map(parse_schedule_execution_row).collect()
    }

    #[instrument(skip(self))]
    async fn count_running_executions(&self, schedule_id: Uuid) -> Result<u32, StoreError> {
        let row = sqlx::query(
            r#"
            SELECT COUNT(*) as count
            FROM durable_schedule_executions
            WHERE schedule_id = $1 AND status = 'running'
            "#,
        )
        .bind(schedule_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to count running executions");
            StoreError::Database(e.to_string())
        })?;

        let count: i64 = row.get("count");
        Ok(count as u32)
    }

    #[instrument(skip(self))]
    async fn last_scheduled_task_pending(&self, schedule_id: Uuid) -> Result<bool, StoreError> {
        let pending: Option<bool> = sqlx::query_scalar(Self::LAST_DISPATCHED_TASK_PENDING)
            .bind(schedule_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| {
                error!(error = %e.with_causes(), "Failed to read the last scheduled task");
                StoreError::Database(e.to_string())
            })?;
        Ok(pending.unwrap_or(false))
    }

    #[instrument(skip(self))]
    async fn get_schedule_stats(&self, schedule_id: Uuid) -> Result<ScheduleStats, StoreError> {
        let row = sqlx::query(
            r#"
            SELECT
                COUNT(*) as total,
                COUNT(*) FILTER (WHERE status = 'completed') as successful,
                COUNT(*) FILTER (WHERE status = 'failed') as failed,
                COUNT(*) FILTER (WHERE status = 'skipped') as skipped,
                -- AVG over an integer column is NUMERIC; cast so it decodes as f64.
                (AVG(duration_ms) FILTER (WHERE duration_ms IS NOT NULL))::FLOAT8 as avg_duration
            FROM durable_schedule_executions
            WHERE schedule_id = $1
            "#,
        )
        .bind(schedule_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to get schedule stats");
            StoreError::Database(e.to_string())
        })?;

        let total: i64 = row.get("total");
        let successful: i64 = row.get("successful");
        let failed: i64 = row.get("failed");
        let skipped: i64 = row.get("skipped");
        let avg_duration: Option<f64> = row.get("avg_duration");

        // Get last execution status
        let last_row = sqlx::query(
            r#"
            SELECT status
            FROM durable_schedule_executions
            WHERE schedule_id = $1
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(schedule_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to get last execution status");
            StoreError::Database(e.to_string())
        })?;

        let last_execution_status = last_row
            .map(|r| {
                let status: String = r.get("status");
                parse_schedule_execution_status(&status)
            })
            .transpose()?;

        Ok(ScheduleStats {
            total_executions: total as u64,
            successful_executions: successful as u64,
            failed_executions: failed as u64,
            skipped_executions: skipped as u64,
            avg_duration_ms: avg_duration.map(|v| v as u64),
            last_execution_status,
        })
    }

    #[instrument(skip(self, instance))]
    async fn register_scheduler_instance(
        &self,
        instance: SchedulerInstanceInfo,
    ) -> Result<(), StoreError> {
        sqlx::query(
            r#"
            INSERT INTO durable_scheduler_instances (instance_id, started_at, last_heartbeat_at, schedules_processed, hostname, version)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (instance_id) DO UPDATE
            SET started_at = $2, last_heartbeat_at = $3, schedules_processed = $4, hostname = $5, version = $6
            "#,
        )
        .bind(&instance.instance_id)
        .bind(instance.started_at)
        .bind(instance.last_heartbeat_at)
        .bind(instance.schedules_processed as i64)
        .bind(&instance.hostname)
        .bind(&instance.version)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to register scheduler instance");
            StoreError::Database(e.to_string())
        })?;

        debug!(instance_id = %instance.instance_id, "registered scheduler instance");
        Ok(())
    }

    #[instrument(skip(self))]
    async fn heartbeat_scheduler_instance(
        &self,
        instance_id: &str,
        schedules_processed: u64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            r#"
            UPDATE durable_scheduler_instances
            SET last_heartbeat_at = NOW(), schedules_processed = $2
            WHERE instance_id = $1
            "#,
        )
        .bind(instance_id)
        .bind(schedules_processed as i64)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to heartbeat scheduler instance");
            StoreError::Database(e.to_string())
        })?;

        Ok(())
    }

    #[instrument(skip(self))]
    async fn list_scheduler_instances(&self) -> Result<Vec<SchedulerInstanceInfo>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT instance_id, started_at, last_heartbeat_at, schedules_processed, hostname, version
            FROM durable_scheduler_instances
            ORDER BY started_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to list scheduler instances");
            StoreError::Database(e.to_string())
        })?;

        Ok(rows
            .into_iter()
            .map(|row| SchedulerInstanceInfo {
                instance_id: row.get("instance_id"),
                started_at: row.get("started_at"),
                last_heartbeat_at: row.get("last_heartbeat_at"),
                schedules_processed: row.get::<i64, _>("schedules_processed") as u64,
                hostname: row.get("hostname"),
                version: row.get("version"),
            })
            .collect())
    }

    #[instrument(skip(self))]
    async fn deregister_scheduler_instance(&self, instance_id: &str) -> Result<(), StoreError> {
        sqlx::query(
            r#"
            DELETE FROM durable_scheduler_instances WHERE instance_id = $1
            "#,
        )
        .bind(instance_id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to deregister scheduler instance");
            StoreError::Database(e.to_string())
        })?;

        debug!(instance_id, "deregistered scheduler instance");
        Ok(())
    }
}
