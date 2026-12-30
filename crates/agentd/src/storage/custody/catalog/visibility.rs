//! Only durable selected sources are recovery inputs. A file linked before
//! its publication transaction commits is not a shipment/restore receipt.
use super::*;

impl Gate {
    pub(in crate::storage::custody) fn public_prefix(&self, name: &str) -> anyhow::Result<bool> {
        self.identity()?;
        let family = name.split('/').next();
        Ok(
            family != self.directory.file_name().and_then(|s| s.to_str())
                && !family.is_some_and(|s| s.starts_with(".archive-stage-")),
        )
    }

    pub(in crate::storage::custody) fn readable(&self, name: &str) -> anyhow::Result<bool> {
        if !self.public_prefix(name)? {
            return Ok(false);
        }
        let mut fields = name.split('/');
        let family = fields.next().unwrap_or_default();
        if matches!(family, "event-custody" | "event-custody-index") {
            return self.indirect_visible(name);
        }
        if family != "shards" {
            return Ok(true);
        }
        let shard = fields.next().unwrap_or_default();
        match fields.next() {
            Some("log") => self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sources WHERE name=?1 AND live=1)",
                    params![name],
                    |row| row.get(0),
                )
                .map_err(Into::into),
            Some("snapshots") => self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1 AND live=1)",
                    params![name],
                    |row| row.get(0),
                )
                .map_err(Into::into),
            Some("packrefs") => {
                let Some(stem) = fields.next().and_then(|leaf| leaf.strip_suffix(".json")) else {
                    return Ok(false);
                };
                if fields.next().is_some() {
                    return Ok(false);
                }
                let base = format!("shards/{shard}/snapshots/{stem}.snap");
                self.db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1 AND live=1)",
                        params![base],
                        |row| row.get(0),
                    )
                    .map_err(Into::into)
            }
            _ => Ok(true),
        }
    }
}
