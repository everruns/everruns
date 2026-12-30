//! Metadata-only fixture setup. Runtime admission uses admit_frames after
//! object validation and live dispatch leases; these helpers cannot dispatch.
use super::*;
impl Gate {
    pub(in crate::storage::custody) fn fixture_prepare(
        &mut self,
        source: [u8; 32],
        references: impl IntoIterator<Item = String>,
        now_ms: i64,
        max_references: usize,
    ) -> anyhow::Result<Intent> {
        self.prepare_with(source, now_ms, max_references, |visit| {
            for object in references {
                visit(object)?;
            }
            Ok(())
        })
    }

    pub(in crate::storage::custody) fn fixture_queued(
        &mut self,
        intent: &Intent,
        now_ms: i64,
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        self.identity()?;
        let changed = self.db.execute(
            "UPDATE intents SET phase=1,touched_at=?3 WHERE id=?1 AND source=?2 AND phase=0 AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata) AND scope IS ?4",
            params![intent.id.as_bytes(), &intent.source, now_ms, self.scope.as_ref().map(|scope| scope.as_slice())],
        )?;
        anyhow::ensure!(changed == 1, "custody intent cannot be dispatched");
        Ok(())
    }
}
