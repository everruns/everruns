//! Ordinary Node wiring behind the explicit native-local profile.
//! Private startup capability binds cache, actor and source identities.
use super::{AppendCustody, Checkpoints, backend, catalog::Catalog, collector};
use crate::{node::NodeConfig, store::Store};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::Duration,
};

// Linear start capability: cloning a prepared binding would allow two Raft
// cores to open the same local WAL while sharing one kernel lease.
pub(crate) struct NodeStorage {
    catalog: Catalog,
    pub(crate) raw: Store,
    pub(crate) managed: Store,
    pub(crate) append: AppendCustody,
    pub(crate) checkpoints: Checkpoints,
    pub(crate) incarnation: u64,
    _local: File,
    node: u64,
    shard: u32,
    directory: (u64, u64),
    members: std::collections::BTreeMap<u64, String>,
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u8,
    identity: ([u8; 16], i64, [u8; 32], [u8; 12], u64),
}

impl NodeStorage {
    pub(super) async fn prepare(catalog: Catalog, cfg: &NodeConfig) -> anyhow::Result<Self> {
        catalog.require_store(&cfg.store)?;
        anyhow::ensure!(
            cfg.store.archive_encoding == crate::store::ArchiveEncoding::Zstd,
            "native Node requires explicit compressed archive encoding"
        );
        let actor = catalog.actor(cfg.node_id).await?;
        let catalog = catalog.with_actor(actor)?;
        let (local, incarnation) = {
            let gate = catalog.acquire().await?;
            let cfg = cfg.clone();
            let owner = catalog
                .owner()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("native Node owner absent"))?;
            tokio::task::spawn_blocking(move || {
                let (_, _, scope) = gate.frame_identity()?;
                let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
                gate.verify_scope(cfg.shard, incarnation)?;
                let members: Vec<_> = cfg.members.keys().copied().collect();
                anyhow::ensure!(
                    members.contains(&cfg.node_id)
                        || (members.is_empty() && gate.joinable_stream()?),
                    "native Node not in seed membership"
                );
                let local = local(&cfg.data_dir, owner.token().local_identity())?;
                gate.register_stream(&members)?;
                Ok::<_, anyhow::Error>((local, incarnation))
            })
            .await??
        };
        let append = AppendCustody::new(catalog.clone());
        let checkpoints = append.checkpoints(cfg.store.clone())?;
        let meta = std::fs::symlink_metadata(&cfg.data_dir)?;
        Ok(Self {
            managed: backend::guarded(&cfg.store, &catalog)?,
            raw: cfg.store.clone(),
            append,
            checkpoints,
            incarnation,
            catalog,
            _local: local,
            node: cfg.node_id,
            shard: cfg.shard,
            directory: (meta.dev(), meta.ino()),
            members: cfg.members.clone(),
        })
    }

    pub(super) async fn with_archive_cadence(
        mut self,
        cadence: super::checkpoints::ArchiveCadence,
    ) -> anyhow::Result<Self> {
        self.checkpoints = self.checkpoints.with_cadence(cadence).await?;
        Ok(self)
    }
    pub(crate) fn validate(&self, cfg: &NodeConfig) -> anyhow::Result<()> {
        self.catalog.require_store(&cfg.store)?;
        let meta = std::fs::symlink_metadata(&cfg.data_dir)?;
        anyhow::ensure!(
            meta.is_dir()
                && (meta.dev(), meta.ino()) == self.directory
                && cfg.shard == self.shard
                && cfg.node_id == self.node
                && cfg.members == self.members,
            "native Node configuration changed after preparation"
        );
        Ok(())
    }

    pub(crate) async fn validate_cache(
        &self,
        snapshot: Option<crate::types::LogId>,
        mut wal: crate::wal::Wal,
    ) -> anyhow::Result<bool> {
        use openraft::{RaftLogReader, storage::RaftLogStorage};
        use sha2::{Digest, Sha256};
        let Some(primary) = self.append.primary_witness().await? else {
            return Ok(false);
        };
        let log = wal.get_log_state().await?;
        let first_actor = self.append.actor().is_some_and(|actor| actor.is_new_slot());
        if first_actor
            && snapshot.is_none()
            && log.last_log_id.is_none()
            && log.last_purged_log_id.is_none()
        {
            // A truly new learner cannot bootstrap an existing native group.
            // A previously used node ID must seed, never return as empty voter.
            anyhow::ensure!(
                !self.bootstrap_needed().await?,
                "new native cache cannot bootstrap over existing primary history"
            );
            return Ok(true);
        }
        if let Some(snapshot) = snapshot {
            if snapshot.index == primary.log.index {
                anyhow::ensure!(
                    snapshot == primary.log,
                    "native cache snapshot conflicts with primary tip"
                );
                return Ok(false);
            }
            if snapshot.index > primary.log.index {
                anyhow::ensure!(
                    snapshot.leader_id >= primary.log.leader_id,
                    "native cache snapshot precedes primary term"
                );
                return Ok(false);
            }
        }
        let first = snapshot.map_or(0, |snapshot| snapshot.index.saturating_add(1));
        anyhow::ensure!(
            wal.covers_local_prefix(first, primary.log.index).await?,
            "native cache misses primary history; preserve it and seed a fresh cache or join a new learner"
        );
        let entries = wal
            .try_get_log_entries(primary.log.index..=primary.log.index)
            .await?;
        let entry = entries
            .first()
            .ok_or_else(|| anyhow::anyhow!("native cache has no witnessed boundary"))?;
        anyhow::ensure!(
            entry.log_id == primary.log,
            "native cache WAL conflicts with primary tip"
        );
        if let Some(hash) = primary.hash {
            anyhow::ensure!(
                <[u8; 32]>::from(Sha256::digest(serde_json::to_vec(entry)?)) == hash,
                "native cache boundary bytes differ from independent primary witness"
            );
        }
        Ok(false)
    }

    pub(crate) async fn bootstrap_needed(&self) -> anyhow::Result<bool> {
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.bootstrap_needed()).await?
    }
    pub(crate) async fn initialized(&self) -> anyhow::Result<()> {
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.initialized()).await?
    }
    pub(crate) async fn collect(
        &self,
        window: Duration,
        now: i64,
        packs: bool,
    ) -> anyhow::Result<crate::restore_points::Collected> {
        let before = now.saturating_sub(i64::try_from(window.as_millis())?);
        let gate = self.catalog.acquire().await?;
        let expired = tokio::task::spawn_blocking(move || {
            let mut gate = gate;
            gate.expire_prepared(before, 512)
        })
        .await??;
        if expired > 0 {
            tracing::info!(expired, "unadmitted custody preparation metadata collected");
        }
        let mut result = collector::bases(&self.catalog, &self.raw, window, now).await?;
        if packs {
            result.packs = collector::packs(&self.catalog, &self.raw, window, now)
                .await?
                .deleted;
        }
        Ok(result)
    }
}

fn open(path: &Path, create: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
}
fn regular(file: &File) -> anyhow::Result<()> {
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0 && meta.len() <= 1024,
        "unqualified native Node marker"
    );
    Ok(())
}
pub(super) fn local(
    directory: &Path,
    identity: ([u8; 16], i64, [u8; 32], [u8; 12], u64),
) -> anyhow::Result<File> {
    let directory_fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory)?;
    super::filesystem::require_native(&directory_fd)?;
    let meta = directory_fd.metadata()?;
    anyhow::ensure!(
        meta.mode() & 0o077 == 0,
        "native Node directory must be private"
    );
    let marker = directory.join("native-node-v1.json");
    let existing = match std::fs::symlink_metadata(&marker) {
        Ok(meta) => {
            anyhow::ensure!(meta.is_file(), "native Node marker has wrong type");
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !existing {
        // Never adopt an unmarked legacy cache. Stop after a bounded first
        // entry, without inspecting checkpoint/WAL contents or repairing it.
        anyhow::ensure!(
            std::fs::read_dir(directory)?.next().is_none(),
            "native Node requires an empty unmarked directory"
        );
    }
    let lock_path = directory.join("native-node-v1.lock");
    let lock = if existing {
        open(&lock_path, false)?
    } else {
        open(&lock_path, true)?
    };
    regular(&lock)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            anyhow::bail!("native Node cache has a live owner")
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    let locked = lock.metadata()?;
    let named_lock = std::fs::symlink_metadata(&lock_path)?;
    anyhow::ensure!(
        locked.dev() == meta.dev()
            && named_lock.is_file()
            && (locked.dev(), locked.ino()) == (named_lock.dev(), named_lock.ino()),
        "native Node cache lock crossed or changed its native domain"
    );
    let expected = Marker {
        version: 1,
        identity,
    };
    if existing {
        let mut file = open(&marker, false)?;
        regular(&file)?;
        let mut bytes = Vec::new();
        (&mut file).take(1025).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() <= 1024 && serde_json::from_slice::<Marker>(&bytes)? == expected,
            "native Node cache belongs to a different stream, node or primary domain"
        );
    } else {
        lock.sync_all()?;
        let mut file = open(&marker, true)?;
        file.write_all(&serde_json::to_vec(&expected)?)?;
        file.sync_all()?;
    }
    directory_fd.sync_all()?;
    let named = std::fs::symlink_metadata(directory)?;
    anyhow::ensure!(
        named.is_dir() && (named.dev(), named.ino()) == (meta.dev(), meta.ino()),
        "native Node directory replaced"
    );
    Ok(lock)
}

#[cfg(test)]
mod tests;
