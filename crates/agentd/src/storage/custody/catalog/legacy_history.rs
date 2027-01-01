//! One quiesced, independently witnessed legacy generation. Imported ranges
//! are immutable source custody, never fabricated native admission intents.
//! Their complete historical closure stays owned until the qualified replay
//! floor passes the handoff. Ordinary base thinning cannot drop it early. Unknown
//! roots fail preparation; unreferenced packs remain ordinarily collectible.
use super::super::legacy_source::LegacyProof;
use super::*;
use crate::restore_points::SnapshotCopy;
use crate::storage::replay_manifest::retained::Observed;

pub(in crate::storage::custody) struct Archive {
    pub copy: SnapshotCopy,
    pub seal: super::super::migration_history_header::Header,
}

impl Catalog {
    pub(in crate::storage::custody) fn import_legacy_history(
        &self,
        source: &LegacyProof,
        raw: &crate::store::Store,
        head: &SnapshotCopy,
        observed: Observed,
        archives: Vec<Archive>,
    ) -> anyhow::Result<()> {
        source.check()?;
        self.require_profile(2)?;
        self.require_import_target()?;
        let mut gate = self.gate()?;
        gate.require_store(raw)?;
        gate.verify_scope(0, source.incarnation())?;
        let (_, _, scope) = gate.frame_identity()?;
        let head = super::super::relative(raw, &head.key)?;
        let empty: bool = gate.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM streams) AND NOT EXISTS(SELECT 1 FROM intents) AND NOT EXISTS(SELECT 1 FROM sources)", [], |r| r.get(0))?;
        anyhow::ensure!(
            empty,
            "legacy history import requires an unpublished initial target"
        );
        anyhow::ensure!(
            !archives.is_empty()
                && archives.len() <= 512
                && observed.last_index == source.committed().index
                && observed.last_protocol == Some(source.protocol())
                && observed.base.inc == source.incarnation(),
            "legacy history differs from stopped source boundary"
        );
        anyhow::ensure!(
            archives.iter().any(|a| a.copy.inc == observed.base.inc
                && a.copy.index == observed.base.index
                && a.copy.clock_ms == observed.base.clock_ms
                && a.copy.stored_ms == observed.base.stored_ms),
            "legacy history base is absent"
        );
        let roots = verified_roots(raw, &observed)?;
        source.check()?;
        let tx = gate
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        let selected: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1 AND scope=?2 AND idx=?3 AND log=?4 AND live=1)", params![&head, &scope, i64::try_from(source.committed().index)?, &super::sources::log_bytes(source.committed())], |r| r.get(0))?;
        anyhow::ensure!(
            selected,
            "history closure needs its durable final handoff base"
        );
        tx.execute_batch("CREATE TABLE legacy_history(scope BLOB PRIMARY KEY CHECK(length(scope)=12),head TEXT NOT NULL,tip BLOB NOT NULL CHECK(length(tip)=24),first_index INTEGER NOT NULL,through_index INTEGER NOT NULL); CREATE TABLE legacy_history_refs(scope BLOB NOT NULL REFERENCES legacy_history(scope),object TEXT NOT NULL,PRIMARY KEY(scope,object)); CREATE INDEX legacy_history_object ON legacy_history_refs(object,scope); CREATE TABLE legacy_history_sources(source TEXT PRIMARY KEY REFERENCES sources(name) ON DELETE CASCADE); CREATE TABLE legacy_history_bases(source TEXT PRIMARY KEY REFERENCES bases(name) ON DELETE CASCADE,header_sha BLOB NOT NULL CHECK(length(header_sha)=32));")?;
        tx.execute(
            "INSERT INTO legacy_history VALUES(?1,?2,?3,?4,?5)",
            params![
                &scope,
                &head,
                &super::sources::log_bytes(source.committed()),
                i64::try_from(observed.base.index)?,
                i64::try_from(source.committed().index)?
            ],
        )?;
        for archive in archives {
            let Archive { copy, seal } = archive;
            let log = seal
                .meta
                .last_log_id
                .ok_or_else(|| anyhow::anyhow!("legacy archive has no boundary"))?;
            anyhow::ensure!(
                copy.inc == source.incarnation()
                    && copy.index == log.index
                    && copy.index <= source.committed().index,
                "legacy archive lies outside the independently closed generation"
            );
            let name = super::super::relative(raw, &copy.key)?;
            // This tagged legacy descriptor commits the original strong
            // metadata+body seal, not a falsely invented native-body hash.
            // It can be a read-only historical source, never a pending target.
            tx.execute(
                "INSERT INTO bases VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1)",
                params![
                    &name,
                    &seal.seal,
                    i64::try_from(seal.body_bytes)?,
                    &scope,
                    i64::try_from(copy.index)?,
                    &super::sources::log_bytes(log),
                    copy.clock_ms,
                    copy.stored_ms
                ],
            )?;
            tx.execute(
                "INSERT INTO legacy_history_bases VALUES(?1,?2)",
                params![&name, &seal.header_sha],
            )?;
        }
        for range in observed.ranges {
            let name = super::super::relative(
                raw,
                &raw.log_key(0, source.incarnation(), range.first, range.last),
            )?;
            let meta = std::fs::symlink_metadata(raw.local_root()?.join(&name))?;
            anyhow::ensure!(
                meta.is_file() && !meta.file_type().is_symlink() && meta.len() == range.bytes,
                "legacy WAL clone differs from qualified immutable range"
            );
            let stored = meta
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis();
            tx.execute(
                "INSERT INTO sources VALUES(?1,?2,?3,?4,?5,?6,1,?7)",
                params![
                    &name,
                    &range.sha256,
                    i64::try_from(range.bytes)?,
                    &scope,
                    i64::try_from(range.first)?,
                    i64::try_from(range.last)?,
                    i64::try_from(stored)?
                ],
            )?;
            tx.execute(
                "INSERT INTO legacy_history_sources VALUES(?1)",
                params![&name],
            )?;
            super::coverage::published(
                &tx,
                &scope,
                i64::try_from(range.first)?,
                i64::try_from(range.last)?,
            )?;
        }
        for name in roots {
            tx.execute(
                "INSERT INTO legacy_history_refs VALUES(?1,?2)",
                params![&scope, name],
            )?;
        }
        tx.commit()?;
        source.check()
    }
}

pub(in crate::storage::custody) fn expected_header(
    db: &sqlite::QueryConnection,
    name: &str,
) -> anyhow::Result<Option<[u8; 32]>> {
    let present: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_history_bases')", [], |r| r.get(0))?;
    if !present {
        return Ok(None);
    }
    let hash: Option<Vec<u8>> = db
        .query_row(
            "SELECT header_sha FROM legacy_history_bases WHERE source=?1",
            params![name],
            |r| r.get(0),
        )
        .optional()?;
    hash.map(|v| {
        v.try_into()
            .map_err(|_| anyhow::anyhow!("legacy archive header commitment is invalid"))
    })
    .transpose()
}
impl Gate {
    pub(in crate::storage::custody) fn legacy_header(
        &self,
        name: &str,
    ) -> anyhow::Result<Option<[u8; 32]>> {
        self.identity()?;
        expected_header(&self.db, name)
    }
}

pub(in crate::storage::custody) fn protected(
    db: &sqlite::QueryConnection,
    object: &str,
) -> anyhow::Result<bool> {
    let present: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_history_refs')", [], |r| r.get(0))?;
    if !present {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM legacy_history_refs r JOIN legacy_history h ON h.scope=r.scope LEFT JOIN scope_floors f ON f.scope=h.scope WHERE r.object=?1 AND (f.idx IS NULL OR f.idx<=h.through_index))",params![object],|r|r.get(0)).map_err(Into::into)
}
impl Gate {
    pub(in crate::storage::custody) fn reap_legacy_history(
        &self,
        scope: &[u8; 12],
        limit: usize,
    ) -> anyhow::Result<usize> {
        self.identity()?;
        anyhow::ensure!(limit <= 512, "legacy history metadata reap exceeds bound");
        let present: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_history_refs')", [], |r| r.get(0))?;
        if !present {
            return Ok(0);
        }
        self.db.execute("DELETE FROM legacy_history_refs WHERE rowid IN (SELECT r.rowid FROM legacy_history_refs r JOIN legacy_history h ON h.scope=r.scope JOIN scope_floors f ON f.scope=h.scope WHERE r.scope=?1 AND f.idx>h.through_index LIMIT ?2)",params![scope,i64::try_from(limit)?]).map_err(Into::into)
    }
}

/// Complete applied closure and physical referent verification, reused by the
/// importer and an opt-in existing-offline-cohort qualification. No payload read.
pub(in crate::storage::custody) fn verified_roots(
    raw: &crate::store::Store,
    observed: &Observed,
) -> anyhow::Result<std::collections::BTreeSet<String>> {
    let base = observed
        .base_roots
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("legacy history lacks complete applied roots"))?;
    let local = super::super::objects::LocalObjects::open(raw)?;
    let mut roots = std::collections::BTreeSet::new();
    let mut add = |packs: &std::collections::BTreeSet<crate::packs::PackId>,
                   legacy: &std::collections::BTreeSet<
        crate::storage::replay_manifest::retained::LegacySegment,
    >|
     -> anyhow::Result<()> {
        for p in packs {
            roots.insert(super::super::relative(raw, &raw.pack_key(*p))?);
        }
        for seg in legacy {
            for key in seg.keys(raw) {
                roots.insert(super::super::relative(raw, &key)?);
            }
        }
        anyhow::ensure!(
            roots.len() <= 2_000_000,
            "legacy history closure budget exceeded"
        );
        Ok(())
    };
    add(&base.packs, &base.legacy_segments)?;
    for entry in &observed.roots {
        add(&entry.packs, &entry.legacy_segments)?;
    }
    for name in &roots {
        local.durable(name)?;
    }
    Ok(roots)
}
