//! Explicit stock migration preparation, never ordinary shutdown behavior.
//! Stop Raft before capturing the committed state; a readable WAL tail or its
//! throttled commit hint cannot authorize a migration boundary.
use super::Node;
use openraft::storage::RaftLogStorage;
use std::{fs::File, io::Write, sync::Arc};

impl Node {
    pub(crate) async fn checkpoint_legacy_migration(self: &Arc<Self>) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.cfg.store.native_profile.is_none()
                && self.cfg.shard == 0
                && self.cfg.node_id == 1
                && self.cfg.members.len() == 1
                && self.cfg.members.contains_key(&1),
            "migration checkpoint requires the existing stock legacy voter"
        );
        // A just-elected leader can still be applying its election entry.
        // Commit a normal empty batch, rather than promoting the readable tail
        // or trusting a throttled disk hint. The final equality check below
        // still rejects any later uncommitted write racing shutdown.
        let barrier = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.raft.client_write(crate::state::Command::Batch {
                commands: Vec::new(),
            }),
        )
        .await
        .map_err(|_| anyhow::anyhow!("migration barrier timed out"))??;
        anyhow::ensure!(
            matches!(barrier.data, crate::state::Response::Batch {ref responses} if responses.is_empty()),
            "migration barrier returned an unexpected response"
        );
        self.raft
            .shutdown()
            .await
            .map_err(|_| anyhow::anyhow!("Raft did not stop for migration"))?;
        let expected = self
            .raft
            .metrics()
            .borrow()
            .last_applied
            .ok_or_else(|| anyhow::anyhow!("migration source has no committed state"))?;
        let mut wal = self.wal.clone();
        let log = wal.get_log_state().await?;
        anyhow::ensure!(
            log.last_log_id == Some(expected),
            "migration checkpoint refuses an unapplied or uncommitted WAL tail"
        );
        // Keep the frozen legacy PITR source continuous all the way to the
        // cutover. A local checkpoint alone is not an off-host archive/WAL
        // receipt, and the normal backup intentionally excludes this cache.
        let incarnation = self.shared.state.read().incarnation;
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.shipper.flush(expected.index, incarnation, || {
                *self.shared.applied.borrow()
            }),
        )
        .await
        .map_err(|_| anyhow::anyhow!("migration final WAL shipment timed out"))??;
        let writer = self.shared.snapshot_writer.clone().lock_owned().await;
        let owner = self.clone();
        tokio::task::spawn_blocking(move || {
            let _writer = writer;
            let dir = owner.cfg.data_dir.join("snapshots");
            std::fs::create_dir_all(&dir)?;
            let free = crate::storage::custody::migration_checkpoint_free(&File::open(&dir)?)?;
            anyhow::ensure!(free >= 3 << 30, "migration checkpoint needs 3GiB reserve");
            let state = owner.shared.state.read();
            anyhow::ensure!(
                state.last_applied == Some(expected),
                "stopped state boundary changed"
            );
            let meta = crate::sm::Meta {
                last_log_id: Some(expected),
                last_membership: state.membership.clone(),
                snapshot_id: format!("legacy-migration-{}", uuid::Uuid::new_v4()),
            };
            struct Bounded<'a> {
                out: &'a mut dyn Write,
                written: u64,
            }
            impl Write for Bounded<'_> {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                    if !self
                        .written
                        .checked_add(b.len() as u64)
                        .is_some_and(|n| n <= 1 << 30)
                    {
                        return Err(std::io::Error::other(
                            "migration checkpoint exceeds 1GiB body bound",
                        ));
                    }
                    let n = self.out.write(b)?;
                    self.written += n as u64;
                    Ok(n)
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    self.out.flush()
                }
            }
            crate::sm::write_snapshot_using(&dir, &meta, |out| {
                let mut out = Bounded { out, written: 0 };
                serde_json::to_writer(&mut out, &*state).map_err(std::io::Error::other)
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .await?
    }
}
