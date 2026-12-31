// Agent schedule triggers, scheduled channel runs and the leased-resource
// sweep, run by the server's cluster job pool.
//
// Decision: these durable activities used to need a worker to claim them,
// though each only called back into the control plane: the trigger and
// channel bodies are server code (`agent_triggers`, `agent_channels`), and the
// sweep claims and settles leases through it. They now run here, on the
// server's own `DirectWorkerAdapters`, through the same activity bodies a
// worker ran (`crate::worker_runtime::task_driver::run_activity`), so a server with
// no workers runs every background job. A v2 org's trigger still starts its
// turn on the org's data plane through the session path, as before.
//
// Decision: they keep their activity type names; schedule and task rows store
// them. A durable claim is exclusive, so during a rolling deploy an old worker
// and a new server can both offer to run them and each task still runs once.
// An error fails the attempt and the store retries it up to the task's max
// attempts, as the worker's task driver did.
//
// Decision: the lease sweep stays in the control plane, not agentd: leased
// resources are control plane records.

use crate::background::cluster_jobs::{ClusterTask, FallibleFuture};
use crate::worker_link::direct_worker_adapters::DirectWorkerAdapters;
use everruns_contracts::error_causes::WithCauses as _;

/// One fallible cluster task per control plane activity
/// (`crate::worker_runtime::activities::CONTROL_PLANE`).
pub fn tasks(adapters: DirectWorkerAdapters) -> Vec<ClusterTask> {
    crate::worker_runtime::activities::CONTROL_PLANE
        .into_iter()
        .map(|activity| {
            let adapters = adapters.clone();
            ClusterTask::fallible(activity, move |task| {
                let adapters = adapters.clone();
                Box::pin(async move {
                    crate::worker_runtime::task_driver::run_activity(&adapters, &task)
                        .await
                        .map_err(|error| {
                            tracing::warn!(
                                task_id = %task.id,
                                activity_type = %task.activity_type,
                                attempt = task.attempt,
                                error = %error.with_causes(),
                                "Control plane activity failed"
                            );
                            format!(
                                "activity_type={} task_id={} attempt={}/{} | error_chain={error:#}",
                                task.activity_type, task.id, task.attempt, task.max_attempts
                            )
                        })
                }) as FallibleFuture
            })
        })
        .collect()
}
