//! Completed inductive metadata closures. Unknown/pending files cannot authorize Ready.
use super::*;
use crate::storage::custody::{
    metadata::{Claim, key},
    objects::LocalObjects,
};
use crate::{
    event_custody::native::{Data, Proof, Source},
    store::Store,
};
use std::collections::BTreeSet;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE indirect(name TEXT PRIMARY KEY,sha256 BLOB NOT NULL CHECK(length(sha256)=32),
        bytes INTEGER NOT NULL CHECK(bytes BETWEEN 1 AND 8388608),
        proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 4096),live INTEGER NOT NULL CHECK(live IN(0,1)));")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT name,sha256,bytes,proof,live FROM indirect LIMIT 0")?;
    Ok(())
}
impl Gate {
    pub(in crate::storage::custody) fn stage_feed_archive(
        &mut self,
        name: &str,
        bytes: usize,
        sha: [u8; 32],
        proof: Proof,
    ) -> anyhow::Result<()> {
        self.identity()?;
        anyhow::ensure!(
            super::super::feed_archive::valid_name(name)
                && bytes <= super::super::feed_archive::MAX_BYTES,
            "invalid native feed publication descriptor"
        );
        anyhow::ensure!(
            matches!(proof, Proof::Feed { .. }),
            "feed archive proof kind differs"
        );
        let proof = serde_json::to_vec(&proof)?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO indirect VALUES(?1,?2,?3,?4,0)",
            params![name, &sha, i64::try_from(bytes)?, &proof],
        )?;
        let same: bool = tx.query_row(
            "SELECT sha256=?2 AND bytes=?3 AND proof=?4 FROM indirect WHERE name=?1",
            params![name, &sha, i64::try_from(bytes)?, &proof],
            |r| r.get(0),
        )?;
        anyhow::ensure!(same, "immutable native feed archive descriptor differs");
        tx.commit()?;
        Ok(())
    }
    fn indirect_proof(&self, store: &Store, name: &str) -> anyhow::Result<Proof> {
        self.require_store(store)?;
        let bytes: Vec<u8> = self.db.query_row(
            "SELECT proof FROM indirect WHERE name=?1 AND live=1",
            params![name],
            |r| r.get(0),
        )?;
        anyhow::ensure!(bytes.len() <= 4096, "native metadata proof exceeds bound");
        LocalObjects::open(store)?.durable(name)?;
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid native metadata proof"))
    }
    pub(in crate::storage::custody) fn indirect_visible(&self, name: &str) -> anyhow::Result<bool> {
        self.identity()?;
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM indirect WHERE name=?1 AND live=1)",
            params![name],
            |r| r.get(0),
        )?)
    }
    pub(in crate::storage::custody) fn require_indirect(
        &self,
        store: &Store,
        name: &str,
    ) -> anyhow::Result<()> {
        self.indirect_proof(store, name)?;
        Ok(())
    }
    pub(in crate::storage::custody) fn feed_claim(
        &self,
        store: &Store,
        claim: &Claim,
    ) -> anyhow::Result<String> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let inc = u64::from_le_bytes(scope[4..].try_into()?).max(1);
        let name = key(&claim.digest, false)?;
        let Proof::Feed {
            shard: source,
            incarnation,
            first,
            last,
        } = self.indirect_proof(store, &name)?
        else {
            anyhow::bail!("native Ready requires a completed feed manifest");
        };
        anyhow::ensure!(
            source == shard
                && incarnation == inc
                && claim.incarnation == inc
                && claim.start <= first
                && last <= claim.through
                && claim.start <= claim.through,
            "native Ready prefix or stream differs"
        );
        Ok(name)
    }
    pub(in crate::storage::custody) fn stage_indirect(
        &mut self,
        store: &Store,
        name: &str,
        bytes: &[u8],
        sha: [u8; 32],
        source: Source,
    ) -> anyhow::Result<()> {
        self.require_store(store)?;
        let (_, _, scope) = self.frame_identity()?;
        let local = LocalObjects::open(store)?;
        // Exact canonical pin identity, not merely a subset or a timed pin.
        let digest = name
            .rsplit('/')
            .next()
            .and_then(|leaf| leaf.strip_suffix(".json"))
            .ok_or_else(|| anyhow::anyhow!("invalid native metadata key"))?;
        self.feed_pin(store, digest, &source.packs)?;
        for pack in &source.packs {
            local.durable(&super::super::relative(store, &store.pack_key(*pack))?)?;
        }
        let proof = match source.data {
            Data::Index {
                from,
                to,
                branch,
                previous,
                jumps,
            } => {
                let first = if let Some(previous) = previous {
                    let Proof::Index {
                        first,
                        to: tail,
                        branch: older,
                        ..
                    } = self.indirect_proof(store, &key(&previous, true)?)?
                    else {
                        anyhow::bail!("native index prefix is not a completed index");
                    };
                    anyhow::ensure!(
                        older == branch && tail.checked_add(1) == Some(from),
                        "native index prefix gap"
                    );
                    first
                } else {
                    from
                };
                for (digest, low, high) in jumps {
                    let Proof::Index {
                        from: actual,
                        to: tail,
                        branch: older,
                        ..
                    } = self.indirect_proof(store, &key(&digest, true)?)?
                    else {
                        anyhow::bail!("native jump is not a completed index");
                    };
                    anyhow::ensure!(
                        (actual, tail, older) == (low, high, branch) && low >= first,
                        "native jump proof differs"
                    );
                }
                Proof::Index {
                    first,
                    from,
                    to,
                    branch,
                }
            }
            Data::Feed {
                shard,
                incarnation,
                first,
                last,
                indexes,
            } => {
                anyhow::ensure!(
                    shard == u32::from_le_bytes(scope[..4].try_into()?)
                        && incarnation == u64::from_le_bytes(scope[4..].try_into()?).max(1),
                    "native feed publisher stream differs"
                );
                for (digest, low, high, branch) in indexes {
                    let Proof::Index {
                        first,
                        to,
                        branch: actual,
                        ..
                    } = self.indirect_proof(store, &key(&digest, true)?)?
                    else {
                        anyhow::bail!("native feed link is not a completed index");
                    };
                    anyhow::ensure!(
                        (first, to, actual) == (low, high, branch),
                        "native feed index closure differs"
                    );
                }
                Proof::Feed {
                    shard,
                    incarnation,
                    first,
                    last,
                }
            }
        };
        let proof = serde_json::to_vec(&proof)?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO indirect VALUES(?1,?2,?3,?4,0)",
            params![name, &sha, i64::try_from(bytes.len())?, &proof],
        )?;
        let same: bool = tx.query_row(
            "SELECT sha256=?2 AND bytes=?3 AND proof=?4 FROM indirect WHERE name=?1",
            params![name, &sha, i64::try_from(bytes.len())?, &proof],
            |r| r.get(0),
        )?;
        anyhow::ensure!(same, "immutable native metadata proof differs");
        tx.commit()?;
        Ok(())
    }
    fn feed_pin(
        &self,
        store: &Store,
        digest: &str,
        packs: &BTreeSet<crate::packs::PackId>,
    ) -> anyhow::Result<()> {
        use sha2::{Digest, Sha256};
        let name = format!("feed-custody/{digest}.json");
        let bytes = serde_json::to_vec(packs)?;
        let sha = Sha256::digest(&bytes);
        let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM pins WHERE name=?1 AND sha256=?2 AND bytes=?3 AND kind=2 AND live=1)",params![&name,&sha[..],i64::try_from(bytes.len())?],|r|r.get(0))?;
        anyhow::ensure!(valid, "native metadata has no exact completed feed pin");
        LocalObjects::open(store)?.durable(&name)?;
        Ok(())
    }
    pub(in crate::storage::custody) fn indirect_live(
        &self,
        name: &str,
        sha: [u8; 32],
    ) -> anyhow::Result<()> {
        self.identity()?;
        anyhow::ensure!(
            self.db.execute(
                "UPDATE indirect SET live=1 WHERE name=?1 AND sha256=?2",
                params![name, &sha]
            )? == 1,
            "native metadata publication changed"
        );
        Ok(())
    }
}
