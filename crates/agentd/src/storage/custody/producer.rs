//! The ordinary Batcher's pre-fragmentation adapter. Encoding runs once on a
//! blocking worker; admission still happens only at the actual Raft enqueue.
use super::{
    catalog::Catalog,
    command::{FrameStream, PreparedCommand},
};
use crate::{
    state::{Command, Response},
    store::Store,
    types::Raft,
};

#[derive(Clone)]
pub(crate) struct Producer {
    catalog: Catalog,
    store: Store,
    raft: Raft,
    owner: tokio::runtime::Handle,
    encoding: std::sync::Arc<tokio::sync::Semaphore>,
    queued_kib: std::sync::Arc<tokio::sync::Semaphore>,
}

pub(crate) struct PreparedFrames {
    frames: FrameStream,
    _bytes: tokio::sync::OwnedSemaphorePermit,
}
impl Iterator for PreparedFrames {
    type Item = Command;
    fn next(&mut self) -> Option<Command> {
        self.frames.next()
    }
}

impl Producer {
    pub(in crate::storage::custody) fn new(
        catalog: Catalog,
        store: Store,
        raft: Raft,
        owner: tokio::runtime::Handle,
    ) -> Self {
        Self {
            catalog,
            store,
            raft,
            owner,
            encoding: std::sync::Arc::new(tokio::sync::Semaphore::new(2)),
            queued_kib: std::sync::Arc::new(tokio::sync::Semaphore::new(128 << 10)),
        }
    }

    pub(crate) async fn prepare(&self, command: Command) -> anyhow::Result<PreparedFrames> {
        // Same single full JSON allocation already needed by multipart writes.
        // Root pages spool separately; limits refuse before any admission.
        let (prepared, bytes) =
            encode_reserved(command, self.encoding.clone(), self.queued_kib.clone()).await?;
        let gate = self.catalog.acquire().await?;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut gate = gate;
            gate.require_store(&store)?;
            let frames = prepared.framed(
                &store,
                &mut gate,
                crate::node::now_ms(),
                65_536,
                32 << 10,
                4096,
            )?;
            Ok(PreparedFrames {
                frames,
                _bytes: bytes,
            })
        })
        .await?
    }

    pub(crate) async fn write(&self, command: Command) -> anyhow::Result<(Response, u64)> {
        let (parts, single) = match command {
            part @ Command::Part { .. } => (vec![part], true),
            Command::Batch { commands } => (commands, false),
            _ => anyhow::bail!("native batcher requires frozen source-bound frames"),
        };
        let gate = self.catalog.acquire().await?;
        let store = self.store.clone();
        let groups = tokio::task::spawn_blocking(move || {
            gate.require_store(&store)?;
            gate.partition(parts, 65_536)
        })
        .await??;
        let mut responses = Vec::new();
        let mut last = 0;
        for parts in groups {
            let count = parts.len();
            let (response, index) = super::dispatch::write(
                &self.catalog,
                &self.store,
                &self.raft,
                parts,
                crate::node::now_ms(),
                &self.owner,
            )
            .await?;
            last = last.max(index);
            if count == 1 {
                responses.push(response);
            } else if let Response::Batch { responses: batch } = response {
                anyhow::ensure!(batch.len() == count, "native group reply count differs");
                responses.extend(batch);
            } else {
                anyhow::bail!("native group returned a non-batch reply");
            }
        }
        if single {
            anyhow::ensure!(responses.len() == 1, "native single reply count differs");
            Ok((responses.remove(0), last))
        } else {
            Ok((Response::Batch { responses }, last))
        }
    }
}

async fn encode_reserved(
    command: Command,
    slots: std::sync::Arc<tokio::sync::Semaphore>,
    queued: std::sync::Arc<tokio::sync::Semaphore>,
) -> anyhow::Result<(PreparedCommand, tokio::sync::OwnedSemaphorePermit)> {
    let (prepared, slot) = encode_owned(command, slots).await?;
    reserve_owned(prepared, slot, queued).await
}

async fn encode_owned(
    command: Command,
    slots: std::sync::Arc<tokio::sync::Semaphore>,
) -> anyhow::Result<(PreparedCommand, tokio::sync::OwnedSemaphorePermit)> {
    let slot = slots.acquire_owned().await?;
    tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>((
            PreparedCommand::encode(&command, 512, 65_536, 64 << 20, 65_536)?,
            slot,
        ))
    })
    .await?
}

async fn reserve_owned(
    prepared: PreparedCommand,
    slot: tokio::sync::OwnedSemaphorePermit,
    queued: std::sync::Arc<tokio::sync::Semaphore>,
) -> anyhow::Result<(PreparedCommand, tokio::sync::OwnedSemaphorePermit)> {
    let reserved = prepared.queued_kib()?;
    anyhow::ensure!(
        reserved as usize <= 128 << 10,
        "native queued command exceeds budget"
    );
    // Keep the encoding slot while waiting: otherwise arbitrarily many
    // completed full buffers could accumulate outside the byte quota.
    let bytes = queued.acquire_many_owned(reserved).await?;
    drop(slot);
    Ok((prepared, bytes))
}

#[cfg(test)]
mod tests;
