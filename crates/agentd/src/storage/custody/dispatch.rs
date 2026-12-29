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
) -> anyhow::Result<(Response, u64)> {
    let gate = catalog.acquire().await?;
    let store = store.clone();
    // The owned worker retains the Gate even if the caller is cancelled.
    // No object read, sync or deletion runs on a Tokio async worker.
    let (gate, parts) = tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        let objects = super::objects::LocalObjects::open(&store)?;
        gate.validate_objects(&objects, &parts, 65_536)?;
        gate.admit_frames(&parts, now_ms)?;
        Ok::<_, anyhow::Error>((gate, parts))
    })
    .await??;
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
    let response = sending
        .map_err(|_| anyhow::anyhow!("custody enqueue timed out; admission uncertain"))??;
    let written = response
        .await
        .map_err(|_| anyhow::anyhow!("custody commit response lost; admission uncertain"))??;
    Ok((written.data, written.log_id.index))
}

#[cfg(test)]
mod tests;
