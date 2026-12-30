//! Native peer liveness, not authentication and never a durable outcome.
//! A copied UUID/lease file is insufficient: the current bounded token must
//! match the native domain and another owner must actually hold its kernel lock.
use super::*;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    sync::Arc,
};

const MAX_TOKEN: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CustodyToken {
    version: u8,
    logical: ([u8; 16], i64),
    native: [u8; 32],
    scope: [u8; 12],
    node: u64,
    boot: Uuid,
}
impl std::fmt::Debug for CustodyToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native actor token")
    }
}
impl CustodyToken {
    pub(crate) const MAX_BYTES: usize = MAX_TOKEN;
    pub(crate) fn encode(self) -> anyhow::Result<String> {
        Ok(serde_json::to_string(&self)?)
    }
    pub(crate) fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(bytes.len() <= MAX_TOKEN, "native actor token exceeds bound");
        let token: Self = serde_json::from_slice(bytes)?;
        anyhow::ensure!(
            token.version == 1 && token.logical.1 > 0 && token.node > 0,
            "unsupported native actor token"
        );
        Ok(token)
    }
    pub(crate) fn node_id(self) -> u64 {
        self.node
    }
    pub(in crate::storage::custody) fn matches_scope(self, scope: [u8; 12]) -> bool {
        self.scope == scope
    }
    pub(in crate::storage::custody) fn local_identity(
        self,
    ) -> ([u8; 16], i64, [u8; 32], [u8; 12], u64) {
        (
            self.logical.0,
            self.logical.1,
            self.native,
            self.scope,
            self.node,
        )
    }
    pub(super) fn slot(self) -> String {
        format!(
            "{}-{}.lease",
            u32::from_le_bytes([self.scope[0], self.scope[1], self.scope[2], self.scope[3]]),
            self.node
        )
    }
}

struct Owner {
    file: File,
    token: CustodyToken,
    directory: PathBuf,
    anchors: super::anchors::Anchors,
    new_slot: bool,
}
#[derive(Clone)]
pub(crate) struct CustodyOwner {
    owner: Arc<Owner>,
    observers: Arc<tokio::sync::Semaphore>,
}

impl Catalog {
    pub(in crate::storage::custody) fn with_actor(
        mut self,
        actor: CustodyOwner,
    ) -> anyhow::Result<Self> {
        {
            let gate = self.gate()?;
            let (id, epoch, scope) = gate.frame_identity()?;
            let token = actor.token();
            actor.check_owned()?;
            anyhow::ensure!(
                token.logical == (id, epoch)
                    && token.scope == scope
                    && token.native == gate.anchors.fingerprint(),
                "native actor belongs to a different catalogue stream"
            );
        }
        self.owner = Some(actor);
        Ok(self)
    }
    pub(in crate::storage::custody) fn owner(&self) -> Option<&CustodyOwner> {
        self.owner.as_ref()
    }
    pub(in crate::storage::custody) async fn actor(
        &self,
        node: u64,
    ) -> anyhow::Result<CustodyOwner> {
        let gate = self.acquire().await?;
        tokio::task::spawn_blocking(move || gate.actor(node)).await?
    }
}
impl Gate {
    fn actor(&self, node: u64) -> anyhow::Result<CustodyOwner> {
        anyhow::ensure!(
            self.frozen.is_none(),
            "recovery capability cannot create a live actor"
        );
        anyhow::ensure!(node > 0, "native actor node id must be positive");
        let logical = self.identity()?;
        let (_, _, scope) = self.frame_identity()?;
        let token = CustodyToken {
            version: 1,
            logical,
            native: self.anchors.fingerprint(),
            scope,
            node,
            boot: Uuid::new_v4(),
        };
        let parent = self.directory.join("actors");
        anyhow::ensure!(
            std::fs::symlink_metadata(&parent)?.mode() & 0o077 == 0,
            "native actor directory must be private"
        );
        let path = parent.join(token.slot());
        let new_slot = self.actor_slot_is_new(node)?;
        let mut file = self.actor_file(node, &path)?;
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(token.encode()?.as_bytes())?;
        file.sync_all()?;
        File::open(parent)?.sync_all()?;
        let actor = CustodyOwner {
            owner: Arc::new(Owner {
                file,
                token,
                directory: self.directory.clone(),
                anchors: self.anchors,
                new_slot,
            }),
            observers: Arc::new(tokio::sync::Semaphore::new(2)),
        };
        actor.check_owned()?;
        Ok(actor)
    }
}
impl CustodyOwner {
    pub(in crate::storage::custody) fn is_new_slot(&self) -> bool {
        self.owner.new_slot
    }
    pub(crate) fn token(&self) -> CustodyToken {
        self.owner.token
    }
    pub(crate) fn check_owned(&self) -> anyhow::Result<()> {
        self.owner.anchors.check(&self.owner.directory)?;
        let live = self.owner.file.metadata()?;
        let named = std::fs::symlink_metadata(
            self.owner
                .directory
                .join("actors")
                .join(self.owner.token.slot()),
        )?;
        anyhow::ensure!(
            named.is_file() && (live.dev(), live.ino()) == (named.dev(), named.ino()),
            "native actor slot replaced"
        );
        Ok(())
    }
    /// No catalogue lock: Raft peer checks must not wait behind a long archive
    /// registration. The owned immutable token and pinned native anchors are
    /// checked against the other live owner's exclusive inode lock.
    pub(in crate::storage::custody) fn observe(&self, token: CustodyToken) -> anyhow::Result<bool> {
        self.check_owned()?;
        let own = self.owner.token;
        if token.version != 1
            || token.logical != own.logical
            || token.native != own.native
            || token.scope != own.scope
            || token.node == 0
        {
            return Ok(false);
        }
        let path = self.owner.directory.join("actors").join(token.slot());
        let before = match std::fs::symlink_metadata(&path) {
            Ok(meta)
                if meta.is_file() && meta.len() <= MAX_TOKEN as u64 && meta.mode() & 0o077 == 0 =>
            {
                meta
            }
            _ => return Ok(false),
        };
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
        {
            Ok(file) => file,
            Err(_) => return Ok(false),
        };
        let after = file.metadata()?;
        if !after.is_file()
            || (before.dev(), before.ino()) != (after.dev(), after.ino())
            || after.len() > MAX_TOKEN as u64
        {
            return Ok(false);
        }
        match file.try_lock_shared() {
            Ok(()) => return Ok(false),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        let mut bytes = Vec::new();
        file.take((MAX_TOKEN + 1) as u64).read_to_end(&mut bytes)?;
        Ok(CustodyToken::decode(&bytes).is_ok_and(|observed| observed == token))
    }
    pub(crate) async fn observe_async(&self, token: CustodyToken) -> anyhow::Result<bool> {
        let permit = self.observers.clone().acquire_owned().await?;
        let actor = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            actor.observe(token)
        })
        .await?
    }
    pub(crate) async fn try_observe_async(
        &self,
        token: CustodyToken,
    ) -> anyhow::Result<Option<bool>> {
        let Ok(permit) = self.observers.clone().try_acquire_owned() else {
            return Ok(None);
        };
        let actor = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            actor.observe(token).map(Some)
        })
        .await?
    }
}

#[cfg(test)]
mod tests;
