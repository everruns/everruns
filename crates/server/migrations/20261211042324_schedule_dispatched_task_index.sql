-- no-transaction
-- Each scheduled-activity dispatch asks whether the task it last enqueued is
-- still pending. A skipped occurrence records an execution with no task, so
-- while a task stays pending every tick adds one more task-less row, and the
-- (schedule_id, created_at DESC) index had to step over all of them to reach
-- the last dispatched task. In prod (2026-12-11) that read ~730k buffers per
-- call and was 60% of the database's load. This index holds only executions
-- that dispatched a task, so the check reads one entry.
CREATE INDEX CONCURRENTLY idx_durable_schedule_executions_dispatched
    ON durable_schedule_executions (schedule_id, created_at DESC)
    WHERE task_id IS NOT NULL;
