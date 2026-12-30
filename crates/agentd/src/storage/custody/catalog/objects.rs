//! Validate every admitted object's physical durability under the same gate
//! used for admission and deletion, without reading any object body.
use super::*;
use crate::state::Command;
use crate::storage::custody::objects::LocalObjects;

impl Gate {
    pub(in crate::storage::custody) fn validate_objects(
        &self,
        objects: &LocalObjects,
        frames: &[Command],
        max_objects: usize,
    ) -> anyhow::Result<()> {
        self.identity()?;
        anyhow::ensure!(
            !frames.is_empty() && frames.len() <= 1024,
            "custody batch size exceeded"
        );
        let mut ids = std::collections::BTreeSet::new();
        let mut remaining = max_objects;
        for command in frames {
            let Command::Part { id, .. } = command else {
                anyhow::bail!("custody validation requires prepared frames");
            };
            if !ids.insert(*id) {
                continue;
            }
            let mut query = self.db.prepare(
                "SELECT d.object FROM dependencies d JOIN intents i ON i.id=d.intent
                 JOIN metadata m ON i.store=m.store AND i.epoch=m.epoch
                 WHERE i.id=?1 AND i.scope IS ?2 AND i.phase IN(0,1) ORDER BY d.object",
            )?;
            let mut rows = query.query(params![
                id.as_bytes(),
                self.scope.as_ref().map(|s| s.as_slice())
            ])?;
            while let Some(row) = rows.next()? {
                anyhow::ensure!(remaining > 0, "custody referent validation budget exceeded");
                remaining -= 1;
                let name = row.get::<_, String>(0)?;
                if name.starts_with("event-custody/") || name.starts_with("event-custody-index/") {
                    anyhow::ensure!(
                        self.indirect_visible(&name)?,
                        "unqualified indirect admission source"
                    );
                }
                objects.durable(&name)?;
            }
        }
        // A missing/wrong-scope/invalid intent cannot gain admission merely
        // because its dependency query was empty. admit_frames validates it.
        Ok(())
    }
}
