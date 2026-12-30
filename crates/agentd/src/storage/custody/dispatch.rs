//! Source-bound enqueue with the exact lock lifetime: serialize admission and
//! send, then release before waiting for storage/quorum. Every uncertain send
//! retains its roots; this module neither retries nor clears that uncertainty.
use super::catalog::Catalog;
use crate::state::{Command, Response};
use crate::types::Raft;

pub(super) async fn write(
    catalog: &Catalog,
    store: &crate::store::Store,
    raft: &Raft,
    parts: Vec<Command>,
    now_ms: i64,
    owner_runtime: &tokio::runtime::Handle,
) -> anyhow::Result<(Response, u64)> {
    let gate = catalog.acquire().await?;
    let store = store.clone();
    // The owned worker retains the Gate even if the caller is cancelled.
    // No object read, sync or deletion runs on a Tokio async worker.
    let (gate, parts, leases) = tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        gate.require_store(&store)?;
        let objects = super::objects::LocalObjects::open(&store)?;
        gate.validate_objects(&objects, &parts, 65_536)?;
        let leases = gate.dispatch_leases(&parts)?;
        gate.admit_frames(&parts, now_ms)?;
        Ok::<_, anyhow::Error>((gate, parts, leases))
    })
    .await??;
    let catalog = catalog.clone();
    let raft = raft.clone();
    // This must be the owning Raft runtime, captured at creation; a cancellable
    // HTTP runtime must not drop the live-send lease while Raft still runs.
    owner_runtime
        .spawn(async move {
            let result: anyhow::Result<(Response, u64)> = async {
                let command = match <[Command; 1]>::try_from(parts) {
                    Ok([command]) => command,
                    Err(commands) => Command::Batch { commands },
                };
                // A successful ff only sends to the core and does not await WAL. Bound
                // the failure path too; cancellation/timeout means uncertain, never abort.
                let sending = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    raft.client_write_ff(command),
                )
                .await;
                drop(gate);
                let response = sending.map_err(|_| {
                    anyhow::anyhow!("custody enqueue timed out; admission uncertain")
                })??;
                let written = response.await.map_err(|_| {
                    anyhow::anyhow!("custody commit response lost; admission uncertain")
                })??;
                Ok((written.data, written.log_id.index))
            }
            .await;
            let cleanup: anyhow::Result<()> = async {
                let gate = catalog.acquire().await?;
                tokio::task::spawn_blocking(move || leases.cleanup(&gate)).await?
            }
            .await;
            if cleanup.is_err() {
                tracing::warn!("dispatch lease cleanup deferred");
            }
            result
        })
        .await?
}

/// A retry here creates only another harmless barrier; it never re-dispatches
/// the uncertain command. Phase 2 rejects all new frame assignments first.
pub(super) async fn fence(
    catalog: &Catalog,
    raft: &Raft,
    id: uuid::Uuid,
    now: i64,
) -> anyhow::Result<u64> {
    {
        let metrics = raft.metrics();
        let metrics = metrics.borrow();
        anyhow::ensure!(
            metrics.current_leader == Some(metrics.id),
            "fencing requires the current leader"
        );
    }
    let gate = catalog.acquire().await?;
    let gate = tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        gate.fencing(id, now)?;
        Ok::<_, anyhow::Error>(gate)
    })
    .await??;
    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        raft.client_write_ff(Command::Batch {
            commands: Vec::new(),
        }),
    )
    .await;
    drop(gate);
    let received = sent.map_err(|_| anyhow::anyhow!("fence enqueue uncertain"))??;
    let written = received
        .await
        .map_err(|_| anyhow::anyhow!("fence commit response lost"))??;
    anyhow::ensure!(
        matches!(written.data,Response::Batch{ref responses} if responses.is_empty()),
        "unexpected fence response"
    );
    let gate = catalog.acquire().await?;
    let index = written.log_id.index;
    tokio::task::spawn_blocking(move || gate.record_fence(id, written.log_id)).await??;
    Ok(index)
}

#[cfg(test)]
mod tests;
