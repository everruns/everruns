---
title: Durable Execution Engine Setup
description: "Run the control plane's PostgreSQL-backed durable task engine: database setup, migrations, the background jobs the API server runs, and how to inspect them."
---

This guide explains the control plane's PostgreSQL-backed durable task engine. The API server runs it in-process: a cluster job pool on every replica claims its background jobs (agent triggers, scheduled channel posts, leased-resource cleanup). There is no separate worker process to deploy.

Agent turns do not run here: sessions live and run in [agentd](/agentd/operations/), the data plane.

## Overview

The durable task engine is PostgreSQL-backed and provides:
- Background tasks with automatic retries
- Distributed task queue: each task runs once across all API server replicas
- Circuit breakers and dead letter queues
- No additional infrastructure required (uses existing PostgreSQL)

## Quick Start

### 1. Prerequisites

- PostgreSQL running and accessible
- `DATABASE_URL` environment variable set
- Server startup applies the embedded migrations, including the background-task tables

### 2. Start the API

```bash
export DATABASE_URL="postgres://postgres:postgres@localhost/everruns"
export DEPLOYMENT_GRADE=dev
export AUTH_MODE=none
export SECRETS_ENCRYPTION_KEY="kek-v1:$(openssl rand -base64 32)"

cargo run -p everruns-server
```

The server registers its system schedules and starts claiming background tasks on startup. To run the whole platform in one process, including a one-node data plane, use `everruns-server all-in-one` instead.

For a non-development deployment, configure `AUTH_MODE=admin`, `full`, or `external` and its required settings as described in [Authentication](/sre/runbooks/authentication/). Keep the encryption key stable across restarts.

### Database Tables

The background-task subsystem uses:

- `durable_workflow_instances` - Workflow state and metadata
- `durable_workflow_events` - Event sourcing log
- `durable_task_queue` - Distributed task queue
- `durable_dead_letter_queue` - Failed tasks for manual inspection
- `durable_workers` - Registration and heartbeats of the replicas claiming tasks
- `durable_circuit_breaker_state` - Circuit breaker states

## Monitoring

### Check Generic Workflow Records

```sql
SELECT id, workflow_type, status, created_at
FROM durable_workflow_instances
WHERE status IN ('pending', 'running')
ORDER BY created_at DESC;
```

### Check Pending Tasks

```sql
SELECT id, workflow_id, activity_type, status, attempt
FROM durable_task_queue
WHERE status = 'pending'
ORDER BY created_at;
```

### Check Dead Letter Queue

```sql
SELECT id, workflow_id, activity_type, last_error, dead_at
FROM durable_dead_letter_queue
ORDER BY dead_at DESC;
```

### Check Claiming Replicas

```sql
SELECT id, status, current_load, last_heartbeat_at
FROM durable_workers
WHERE status = 'active';
```

## Crash Recovery

Every replica sends a heartbeat for each task it runs. If a replica crashes mid-task:

1. The task remains in `claimed` status with a stale `heartbeat_at`
2. The server's stale-task reaper (every 10 seconds) finds claims older than 30 seconds
3. It resets them to `pending`
4. Another replica claims and retries the task

```sql
-- View tasks that may need reclamation
SELECT id, workflow_id, activity_type, claimed_by, heartbeat_at
FROM durable_task_queue
WHERE status = 'claimed'
  AND heartbeat_at < NOW() - INTERVAL '30 seconds';
```

## Troubleshooting

### Background Tasks Not Running

1. Check that at least one API server replica is running and healthy
2. Check its logs for `Control plane activity failed`
3. Check the replicas' heartbeats in `durable_workers`

### Background Tasks Stuck in Running

1. Check for claimed tasks that haven't completed
2. Look for errors in the server logs
3. Check DLQ for failed tasks
4. Wait for stale task reclamation (30s threshold)

### Task Retries Exhausted

Tasks moved to DLQ after exhausting retries:

```sql
-- View DLQ entries
SELECT * FROM durable_dead_letter_queue ORDER BY dead_at DESC;
```

To retry after addressing the cause, use the platform-admin endpoint
`POST /v1/platform/durable/dlq/{dlq_id}/retry` (under your configured API prefix).
It creates a new queued task and records the requeue in one transaction.
Updating `requeued_at` alone does not enqueue any work. Inspect the task's
external effects before retrying it; a retry can repeat them.

Metrics and tracing are covered under [Observability](/observability/opentelemetry/).
