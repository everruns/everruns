//! Quiesced stock single-node source. A copied cache is inspected; opening WAL
//! must never repair the original rollback cache. This grants no activation.
use crate::{cluster::TopologySource, restore::Restored, store::Store, types::LogId};
use openraft::storage::RaftLogStorage;
mod reservations;
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

struct Held {
    root: File,
    lock: File,
    path: PathBuf,
}
/// Every owned blocking worker must retain this capability across cancellation.
#[derive(Clone)]
pub(super) struct StockQuiescence(Arc<Held>);
impl StockQuiescence {
    pub(super) fn require_data(&self, data: &Path) -> anyhow::Result<()> {
        self.check()?;
        let named = std::fs::symlink_metadata(data)?;
        let held = self.0.root.metadata()?;
        anyhow::ensure!(
            named.is_dir()
                && !named.file_type().is_symlink()
                && (named.dev(), named.ino()) == (held.dev(), held.ino()),
            "migration process lease belongs to another data directory"
        );
        Ok(())
    }
    pub(super) fn acquire(data: &Path) -> anyhow::Result<Self> {
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(data)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(data.join("everruns.lock"))?;
        let m = lock.metadata()?;
        // SAFETY: geteuid takes no pointers or other arguments.
        let uid = unsafe { libc::geteuid() };
        anyhow::ensure!(
            m.is_file() && m.len() == 0 && m.uid() == uid && m.mode() & 0o022 == 0,
            "stock migration requires the existing owned process lock"
        );
        lock.try_lock().map_err(|_| {
            anyhow::anyhow!("stock application is still running or process lock unavailable")
        })?;
        let held = Self(Arc::new(Held {
            root,
            lock,
            path: data.canonicalize()?,
        }));
        held.check()?;
        Ok(held)
    }
    pub(super) fn check(&self) -> anyhow::Result<()> {
        for (path, held) in [
            (&self.0.path, &self.0.root),
            (&self.0.path.join("everruns.lock"), &self.0.lock),
        ] {
            let named = std::fs::symlink_metadata(path)?;
            let actual = held.metadata()?;
            anyhow::ensure!(
                (named.dev(), named.ino()) == (actual.dev(), actual.ino())
                    && !named.file_type().is_symlink(),
                "stock migration ownership domain changed"
            );
        }
        Ok(())
    }
}
pub(super) struct LegacySource {
    state: Restored,
    proof: LegacyProof,
}
/// The source lease and durable boundary outlive the populated restore state.
/// After staging the current base, historical qualification needs one state,
/// not the current state retained beside another full replay state.
pub(super) struct LegacyProof {
    incarnation: u64,
    protocol: u32,
    clock_ms: i64,
    membership: openraft::StoredMembership<u64, openraft::BasicNode>,
    committed: LogId,
    members: std::collections::BTreeMap<u64, String>,
    primary: Store,
    cache_identity: (u64, u64),
    quiescence: StockQuiescence,
    reservations: reservations::Reservations,
}
impl std::ops::Deref for LegacySource {
    type Target = LegacyProof;
    fn deref(&self) -> &Self::Target {
        &self.proof
    }
}
impl LegacyProof {
    pub(super) fn incarnation(&self) -> u64 {
        self.incarnation
    }
    pub(super) fn protocol(&self) -> u32 {
        self.protocol
    }
    pub(super) fn clock_ms(&self) -> i64 {
        self.clock_ms
    }
    pub(super) fn membership(&self) -> &openraft::StoredMembership<u64, openraft::BasicNode> {
        &self.membership
    }
    pub(super) fn cache_identity(&self) -> (u64, u64) {
        self.cache_identity
    }
    pub(super) fn clone_quiescence(&self) -> StockQuiescence {
        self.quiescence.clone()
    }
    pub(super) fn check(&self) -> anyhow::Result<()> {
        self.quiescence.check()?;
        self.reservations.check()
    }
    pub(super) fn reserved_incarnation_floor(&self) -> u64 {
        self.reservations.floor
    }
    pub(super) fn committed(&self) -> LogId {
        self.committed
    }
    pub(super) fn members(&self) -> &std::collections::BTreeMap<u64, String> {
        &self.members
    }
    pub(super) fn primary(&self) -> &Store {
        &self.primary
    }

    /// A readable survivor is not proof that the off-host-backed legacy store
    /// contains the final committed range. The explicit shutdown checkpoint
    /// flushes it; independently verify that result before selecting a native
    /// namespace or resuming the cache/profile handoff. This is only the active
    /// boundary, not proof of every older generation or PITR root.
    pub(super) async fn verify_archived_boundary(&self) -> anyhow::Result<()> {
        self.check()?;
        let shipped = crate::restore::state_at_known_tip(
            &self.primary,
            0,
            crate::restore::ShippedTip {
                incarnation: self.incarnation,
                last_index: self.committed.index,
            },
        )
        .await?;
        anyhow::ensure!(
            shipped.state.last_applied == Some(self.committed)
                && shipped.state.active_protocol_version() == self.protocol()
                && shipped.state.parts.is_empty(),
            "legacy archive-only boundary differs from the stopped committed source"
        );
        drop(shipped);
        self.check()
    }
}
impl LegacySource {
    pub(super) fn state(&self) -> &Restored {
        &self.state
    }
    pub(super) fn into_proof(self) -> LegacyProof {
        self.proof
    }

    /// Only the stock layout and one voter are supported. A new URI does not
    /// authorize a different topology, copied lock domain or uncommitted tail.
    pub(super) async fn inspect(
        data: &Path,
        cache_copy: &Path,
        max_cache_bytes: u64,
    ) -> anyhow::Result<Self> {
        Self::inspect_using(data, cache_copy, max_cache_bytes, None).await
    }
    pub(super) async fn inspect_preserved(
        data: &Path,
        cache_copy: &Path,
        max_cache_bytes: u64,
        operation: uuid::Uuid,
    ) -> anyhow::Result<Self> {
        Self::inspect_using(data, cache_copy, max_cache_bytes, Some(operation)).await
    }
    async fn inspect_using(
        data: &Path,
        cache_copy: &Path,
        max_cache_bytes: u64,
        operation: Option<uuid::Uuid>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            max_cache_bytes > 0 && max_cache_bytes <= 8 << 30,
            "migration cache bound invalid"
        );
        let quiescence = StockQuiescence::acquire(data)?;
        let cache = if let Some(operation) = operation {
            super::migration_journal::Journal::reopen(data, &quiescence)?
                .locations(&quiescence, operation)?
                .0
        } else {
            data.join("agentd/node")
        };
        for path in [data.join("agentd"), cache.clone(), data.join("store")] {
            let meta = std::fs::symlink_metadata(path)?;
            anyhow::ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "legacy layout crossed a symlink or missing directory"
            );
        }
        let topology_path = data.join("agentd/topology.json");
        let topology_meta = std::fs::symlink_metadata(&topology_path)?;
        anyhow::ensure!(
            topology_meta.is_file()
                && !topology_meta.file_type().is_symlink()
                && topology_meta.len() <= 64 << 10,
            "legacy topology is not a bounded regular file"
        );
        let topology = TopologySource::File(topology_path.clone()).read()?;
        anyhow::ensure!(
            topology.shards.len() == 1,
            "migration only supports one stock shard"
        );
        let members = topology
            .shards
            .get(&0)
            .ok_or_else(|| anyhow::anyhow!("stock shard zero missing"))?
            .clone();
        anyhow::ensure!(
            members.len() == 1 && members.contains_key(&1),
            "migration requires the existing single voter"
        );
        let address: std::net::SocketAddr = members[&1].parse()?;
        anyhow::ensure!(
            address.ip().is_loopback() && address.port() > 0,
            "migration must preserve the existing loopback endpoint"
        );
        let root = data.join("store");
        anyhow::ensure!(
            !root.join(".custody").try_exists()? && !root.join(".native-store-id").try_exists()?,
            "source is not an unmigrated legacy namespace"
        );
        anyhow::ensure!(
            !cache.join("native-node-v1.json").try_exists()?,
            "source cache is already native"
        );
        let cache_meta = std::fs::symlink_metadata(&cache)?;
        let cache_identity = (cache_meta.dev(), cache_meta.ino());
        let source_cache = cache.clone();
        let target_cache = cache_copy.to_path_buf();
        let owner = quiescence.clone();
        tokio::task::spawn_blocking(move || {
            owner.check()?;
            let result = super::migration_clone::cow_tree_into(
                &source_cache,
                &target_cache,
                &[],
                4096,
                max_cache_bytes,
            )?;
            owner.check()?;
            Ok::<_, anyhow::Error>(result)
        })
        .await??;
        let mut wal = crate::wal::Wal::open(cache_copy.join("wal"))?;
        let hint = wal.read_committed().await?;
        drop(wal);
        // The WAL's persisted commit hint is deliberately throttled. A sealed
        // local snapshot is another independent committed boundary, not an
        // inference from the last readable WAL entry. Verify its entire body
        // through a fixed-size projection before using its metadata.
        #[derive(serde::Deserialize)]
        struct Boundary {
            last_applied: Option<LogId>,
        }
        let checkpoint = match crate::sm::open_snapshot_file(&cache_copy.join("snapshots"))? {
            Some((_, file)) => {
                let (meta, body): (_, Boundary) = crate::sm::project_archived_reader(
                    std::io::BufReader::with_capacity(64 << 10, file),
                )?;
                anyhow::ensure!(
                    meta.last_log_id == body.last_applied,
                    "legacy checkpoint boundary disagrees with its sealed body"
                );
                body.last_applied
            }
            None => None,
        };
        let committed = [hint, checkpoint]
            .into_iter()
            .flatten()
            .max_by_key(|id| id.index)
            .ok_or_else(|| {
                anyhow::anyhow!("legacy cache has no independent durable committed boundary")
            })?;
        let primary = Store::open(
            url::Url::from_directory_path(root)
                .map_err(|_| anyhow::anyhow!("legacy source path invalid"))?
                .as_str(),
        )?;
        let state = crate::restore::with_survivor(&primary, 0, cache_copy).await?;
        anyhow::ensure!(
            state.state.last_applied == Some(committed),
            "migration refuses an uncommitted or unwitnessed survivor tail"
        );
        anyhow::ensure!(
            state.state.parts.is_empty(),
            "migration cannot discard partial command assemblies"
        );
        anyhow::ensure!(
            state
                .state
                .membership
                .membership()
                .voter_ids()
                .collect::<Vec<_>>()
                == vec![1],
            "source membership differs from the stock endpoint"
        );
        quiescence.check()?;
        let after = std::fs::symlink_metadata(&topology_path)?;
        anyhow::ensure!(
            (
                after.dev(),
                after.ino(),
                after.len(),
                after.mtime(),
                after.mtime_nsec()
            ) == (
                topology_meta.dev(),
                topology_meta.ino(),
                topology_meta.len(),
                topology_meta.mtime(),
                topology_meta.mtime_nsec()
            ),
            "legacy topology changed during source proof"
        );
        let reservations =
            reservations::Reservations::inspect(&primary.local_root()?, state.state.incarnation)?;
        let proof = LegacyProof {
            incarnation: state.state.incarnation,
            protocol: state.state.active_protocol_version(),
            clock_ms: state.state.clock_ms,
            membership: state.state.membership.clone(),
            cache_identity,
            committed,
            members,
            primary,
            quiescence,
            reservations,
        };
        Ok(Self { state, proof })
    }
}

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
pub(in crate::storage::custody) mod actual_cold;

#[cfg(test)]
mod actual_history;
