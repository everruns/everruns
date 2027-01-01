//! Only durable selected sources are recovery inputs. A file linked before
//! its publication transaction commits is not a shipment/restore receipt.
use super::*;

/// Shared selection rules for live handles and a sealed backup catalogue.
/// The backup view has no Gate, actor lease or writer capability.
pub(in crate::storage::custody) struct Visibility<'a> {
    pub db: &'a sqlite::QueryConnection,
    pub private_name: &'a str,
    pub frozen_scope: Option<[u8; 12]>,
}
impl Visibility<'_> {
    pub(in crate::storage::custody) fn feed_archive_seal(
        &self,
        name: &str,
    ) -> anyhow::Result<Option<(u64, [u8; 32])>> {
        if !name.starts_with("feed/") || !name.ends_with(".native1.json") {
            return Ok(None);
        }
        let row: Option<(i64, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT bytes,sha256 FROM indirect WHERE name=?1 AND live=1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(bytes, sha)| {
            let bytes = u64::try_from(bytes)?;
            anyhow::ensure!(
                bytes > 0 && bytes <= super::super::feed_archive::MAX_BYTES as u64,
                "feed archive integrity bound differs"
            );
            Ok((
                bytes,
                sha.try_into()
                    .map_err(|_| anyhow::anyhow!("feed archive digest malformed"))?,
            ))
        })
        .transpose()
    }

    fn feed_archive_visible(&self, name: &str) -> anyhow::Result<bool> {
        let proof: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT proof FROM indirect WHERE name=?1 AND live=1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(proof) = proof else {
            return Ok(false);
        };
        anyhow::ensure!(proof.len() <= 4096, "feed archive proof exceeds bound");
        let crate::event_custody::native::Proof::Feed {
            shard,
            incarnation,
            first,
            last,
        } = serde_json::from_slice(&proof)?
        else {
            anyhow::bail!("feed archive selection kind differs");
        };
        anyhow::ensure!(
            name == format!(
                "feed/shard-{shard}/{incarnation}/{:020}-{:010}-{:020}-{:010}.native1.json",
                first.0, first.1, last.0, last.1
            ),
            "feed archive selection identity differs"
        );
        let active: Option<i64> = self
            .db
            .query_row(
                "SELECT incarnation FROM streams WHERE shard=?1",
                params![shard],
                |r| r.get(0),
            )
            .optional()?;
        let mut maximum = active.map(u64::try_from).transpose()?.map(|i| i.max(1));
        if let Some(scope) = self.frozen_scope
            && scope[..4] == shard.to_le_bytes()
        {
            maximum = Some(u64::from_le_bytes(scope[4..].try_into()?).max(1));
        }
        Ok(maximum.is_none_or(|maximum| incarnation <= maximum))
    }
    fn source_visible(&self, name: &str, base: bool) -> anyhow::Result<bool> {
        let query = if base {
            "SELECT scope FROM bases WHERE name=?1 AND live=1"
        } else {
            "SELECT scope FROM sources WHERE name=?1 AND live=1"
        };
        let scope: Option<Vec<u8>> = self
            .db
            .query_row(query, params![name], |row| row.get(0))
            .optional()?;
        let Some(scope) = scope else { return Ok(false) };
        let scope: [u8; 12] = scope
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid selected source scope"))?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        let active: Option<i64> = self
            .db
            .query_row(
                "SELECT incarnation FROM streams WHERE shard=?1",
                params![shard],
                |row| row.get(0),
            )
            .optional()?;
        // Standalone source catalogues retain their selected-source semantics.
        // A registered native group never exposes a future physical base to
        // ordinary readers before its atomic active-generation handoff.
        let Some(active) = active else {
            return Ok(true);
        };
        let mut maximum = u64::try_from(active)?;
        if let Some(view) = self.frozen_scope
            && view[..4] == scope[..4]
        {
            // acquire() already qualified this exact owned source/target view.
            // An old recovery view still sees only the old prefix.
            maximum = u64::from_le_bytes(view[4..].try_into()?);
        }
        Ok(incarnation <= maximum)
    }

    pub(in crate::storage::custody) fn public_prefix(&self, name: &str) -> anyhow::Result<bool> {
        let family = name.split('/').next();
        Ok(family != Some(self.private_name)
            && family != Some(".native-store-id")
            && !family.is_some_and(|s| s.starts_with(".archive-stage-")))
    }

    pub(in crate::storage::custody) fn readable(&self, name: &str) -> anyhow::Result<bool> {
        if !self.public_prefix(name)? {
            return Ok(false);
        }
        let mut fields = name.split('/');
        let family = fields.next().unwrap_or_default();
        if family == "feed" && name.ends_with(".native1.json") {
            return self.feed_archive_visible(name);
        }
        if matches!(family, "event-custody" | "event-custody-index") {
            return self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM indirect WHERE name=?1 AND live=1)",
                    params![name],
                    |r| r.get(0),
                )
                .map_err(Into::into);
        }
        if family != "shards" {
            return Ok(true);
        }
        let shard = fields.next().unwrap_or_default();
        match fields.next() {
            Some("log") => self.source_visible(name, false),
            Some("snapshots") => self.source_visible(name, true),
            Some("packrefs") => {
                let Some(stem) = fields.next().and_then(|leaf| leaf.strip_suffix(".json")) else {
                    return Ok(false);
                };
                if fields.next().is_some() {
                    return Ok(false);
                }
                let base = format!("shards/{shard}/snapshots/{stem}.snap");
                self.source_visible(&base, true)
            }
            _ => Ok(true),
        }
    }
}

impl Gate {
    pub(in crate::storage::custody) fn feed_archive_seal(
        &self,
        name: &str,
    ) -> anyhow::Result<Option<(u64, [u8; 32])>> {
        self.visibility()?.feed_archive_seal(name)
    }
    fn visibility(&self) -> anyhow::Result<Visibility<'_>> {
        self.identity()?;
        Ok(Visibility {
            db: &self.db,
            private_name: self
                .directory
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| anyhow::anyhow!("native metadata directory invalid"))?,
            frozen_scope: self.frozen.as_ref().and(self.scope),
        })
    }
    pub(in crate::storage::custody) fn public_prefix(&self, name: &str) -> anyhow::Result<bool> {
        self.visibility()?.public_prefix(name)
    }
    pub(in crate::storage::custody) fn readable(&self, name: &str) -> anyhow::Result<bool> {
        self.visibility()?.readable(name)
    }
}
