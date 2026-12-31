//! Read-only historical selection. A closed-generation ledger is independent
//! of the object listing; it must prove the old tail as well as the active one.
use super::*;

fn scope(shard: u32, incarnation: u64) -> [u8; 12] {
    let mut value = [0; 12];
    value[..4].copy_from_slice(&shard.to_le_bytes());
    value[4..].copy_from_slice(&incarnation.to_le_bytes());
    value
}

impl NativeBackupReader {
    /// Read a retained point without writer authority or protocol conversion.
    /// A quiet wall-clock gap is valid; only captured history can be returned.
    /// Historical selection never conceals a missing active or closed tail.
    pub async fn restore_at(
        &self,
        shard: u32,
        at_ms: i64,
    ) -> anyhow::Result<crate::restore::Restored> {
        let newest = self.restore_prefix(shard).await?;
        let active = newest.state.incarnation;
        drop(newest); // Never retain two populated states while decoding.
        let selected = self
            .view
            .snapshot_copies(shard)
            .await?
            .into_iter()
            .filter(|base| base.clock_ms <= at_ms)
            .max_by_key(|base| (base.inc, base.index))
            .ok_or_else(|| {
                anyhow::anyhow!("historical selection precedes the retained backup base")
            })?;
        let source = scope(shard, selected.inc);
        let view =
            super::super::backend::captured_scope(&self.raw, self.captured.clone(), Some(source));
        if selected.inc != active {
            let log = self.captured.query(|db| {
                let log = super::super::catalog::captured_closed_witness(
                    db,
                    source,
                    scope(shard, active),
                )?;
                let witness = super::super::catalog::captured_primary_witness(db, source)?
                    .ok_or_else(|| {
                        anyhow::anyhow!("captured history has no retained prefix witness")
                    })?;
                anyhow::ensure!(
                    witness.log == log,
                    "closed history coverage differs from transition witness"
                );
                Ok(log)
            })?;
            let prefix = crate::restore::state_at_known_tip(
                &view,
                shard,
                crate::restore::ShippedTip {
                    incarnation: selected.inc,
                    last_index: log.index,
                },
            )
            .await?;
            anyhow::ensure!(
                prefix.state.last_applied == Some(log),
                "captured historical boundary differs"
            );
            drop(prefix);
        }
        let restored = crate::restore::state_at(&view, shard, Some(at_ms)).await?;
        self.captured.check()?;
        Ok(restored)
    }
}
