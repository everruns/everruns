//! Durable rebuild identity before any target-generation publication. Arming
//! is intentionally one-way here: no failure, cancellation or retry may thaw
//! the previous generation after a target write could have started.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Eq)]
pub(in crate::storage::custody) struct RebuildPlan {
    pub owner: Uuid,
    pub scope: [u8; 12],
    pub incarnation: u64,
    pub log: crate::types::LogId,
    pub hash: Option<[u8; 32]>,
    pub branch: u64,
    pub members: BTreeMap<u64, String>,
    pub at_ms: Option<i64>,
}
// Newest recovery retains the exact legacy intent encoding. A historical
// choice has a versioned envelope in the same durable intent: an old recovery
// binary rejects it rather than silently resuming it as newest-state recovery.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalIntent {
    native_pitr: u8,
    at_ms: i64,
    members: BTreeMap<u64, String>,
}
fn intent_bytes(members: &BTreeMap<u64, String>, at_ms: Option<i64>) -> anyhow::Result<Vec<u8>> {
    match at_ms {
        None => Ok(serde_json::to_vec(members)?),
        Some(at_ms) => Ok(serde_json::to_vec(&HistoricalIntent {
            native_pitr: 1,
            at_ms,
            members: members.clone(),
        })?),
    }
}
fn intent_members(bytes: &[u8]) -> anyhow::Result<(BTreeMap<u64, String>, Option<i64>)> {
    if let Ok(members) = serde_json::from_slice(bytes) {
        return Ok((members, None));
    }
    let point: HistoricalIntent = serde_json::from_slice(bytes)?;
    anyhow::ensure!(point.native_pitr == 1, "unsupported native PITR intent");
    Ok((point.members, Some(point.at_ms)))
}
impl RebuildPlan {
    fn intent_bytes(&self) -> anyhow::Result<Vec<u8>> {
        intent_bytes(&self.members, self.at_ms)
    }

    pub(super) fn membership(&self) -> openraft::StoredMembership<u64, openraft::BasicNode> {
        let voters = self
            .members
            .keys()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let nodes = self
            .members
            .iter()
            .map(|(id, addr)| (*id, openraft::BasicNode { addr: addr.clone() }))
            .collect::<BTreeMap<_, _>>();
        openraft::StoredMembership::new(
            Some(self.log),
            openraft::Membership::new(vec![voters], nodes),
        )
    }
}

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE rebuild_plans(
        shard INTEGER PRIMARY KEY REFERENCES streams(shard),
        owner BLOB NOT NULL CHECK(length(owner)=16),scope BLOB NOT NULL CHECK(length(scope)=12),
        incarnation INTEGER NOT NULL CHECK(incarnation>=2),
        log BLOB NOT NULL CHECK(length(log)=24),sha BLOB CHECK(sha IS NULL OR length(sha)=32),
        branch BLOB NOT NULL CHECK(length(branch)=8),members BLOB NOT NULL CHECK(length(members)<=65536),
        phase INTEGER NOT NULL CHECK(phase IN(0,1)));")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT shard,owner,scope,incarnation,log,sha,branch,members,phase FROM rebuild_plans LIMIT 0")?;
    Ok(())
}
impl freezing::Frozen {
    pub(super) async fn rebuild_armed(&self, plan: &RebuildPlan) -> anyhow::Result<bool> {
        let gate = self.catalog.acquire().await?;
        let plan = plan.clone();
        tokio::task::spawn_blocking(move || {
            let current = gate.plan_rebuild(&plan.intent_bytes()?)?;
            anyhow::ensure!(current == plan, "native rebuild intent differs");
            Ok(gate.db.query_row(
                "SELECT phase=1 FROM rebuild_plans WHERE owner=?1",
                params![plan.owner.as_bytes()],
                |row| row.get(0),
            )?)
        })
        .await?
    }
    /// Only the exact owned, armed intent may encode/publish its target scope.
    /// This is not an CustodyOwner or ordinary-reader activation capability.
    pub(in crate::storage::custody) async fn target_catalog(
        &self,
        plan: &RebuildPlan,
    ) -> anyhow::Result<Catalog> {
        let gate = self.catalog.acquire().await?;
        let expected = plan.clone();
        tokio::task::spawn_blocking(move || {
            let current = gate.plan_rebuild(&expected.intent_bytes()?)?;
            anyhow::ensure!(current == expected, "native rebuild target intent differs");
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        let shard = u32::from_le_bytes(plan.scope[..4].try_into()?);
        let target = self.catalog.clone().scoped(shard, plan.incarnation);
        drop(target.acquire().await?); // Active/armed owner and mutex checked.
        Ok(target)
    }

    pub(in crate::storage::custody) async fn plan_rebuild(
        &self,
        members: &BTreeMap<u64, String>,
    ) -> anyhow::Result<RebuildPlan> {
        self.plan_rebuild_at(members, None).await
    }

    pub(in crate::storage::custody) async fn plan_rebuild_at(
        &self,
        members: &BTreeMap<u64, String>,
        at_ms: Option<i64>,
    ) -> anyhow::Result<RebuildPlan> {
        let encoded = intent_bytes(members, at_ms)?;
        anyhow::ensure!(
            !members.is_empty()
                && members.len() <= 128
                && encoded.len() <= 65_536
                && members
                    .iter()
                    .all(|(id, address)| *id > 0 && !address.is_empty() && address.len() <= 2048),
            "native rebuild membership must be nonempty and bounded"
        );
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.plan_rebuild(&encoded)).await?
    }

    /// Called BEFORE exposing target scope/writing an archive or local seed.
    /// The complete writer/activation adapter is a separate qualification gate.
    pub(in crate::storage::custody) async fn arm_rebuild(
        &self,
        plan: &RebuildPlan,
    ) -> anyhow::Result<()> {
        let gate = self.catalog.acquire().await?;
        let plan = plan.clone();
        tokio::task::spawn_blocking(move || {
            let current = gate.plan_rebuild(&plan.intent_bytes()?)?;
            anyhow::ensure!(current==plan,"native rebuild plan changed");
            let shard=u32::from_le_bytes(plan.scope[..4].try_into()?);
            anyhow::ensure!(gate.db.execute("UPDATE rebuild_plans SET phase=1 WHERE shard=?1 AND owner=?2 AND phase IN(0,1)",
                params![shard,plan.owner.as_bytes()])?==1,"native rebuild plan absent");
            Ok::<_,anyhow::Error>(())
        }).await?
    }
}
impl Gate {
    pub(super) fn verify_rebuild(&self, plan: &RebuildPlan) -> anyhow::Result<()> {
        let owner = self
            .frozen
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("native rebuild owner absent"))?;
        owner.check()?;
        anyhow::ensure!(owner.id() == plan.owner, "native rebuild owner differs");
        let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM rebuild_plans WHERE owner=?1 AND scope=?2 AND incarnation=?3 AND log=?4 AND sha IS ?5 AND branch=?6 AND members=?7 AND phase=1)",
            params![plan.owner.as_bytes(),&plan.scope,i64::try_from(plan.incarnation)?,&super::sources::log_bytes(plan.log),plan.hash.as_ref().map(|hash|hash.as_slice()),&plan.branch.to_le_bytes(),&plan.intent_bytes()?],|row|row.get(0))?;
        anyhow::ensure!(valid, "native armed rebuild identity differs");
        Ok(())
    }
    pub(in crate::storage::custody) fn require_recovery_base_write(
        &self,
        log: crate::types::LogId,
        target_only: bool,
        snapshot_id: Option<&str>,
    ) -> anyhow::Result<()> {
        let Some(owner) = &self.frozen else {
            return Ok(());
        };
        owner.check()?;
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        let armed: Option<(i64, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT incarnation,log FROM rebuild_plans WHERE shard=?1 AND owner=?2 AND phase=1",
                params![shard, owner.id().as_bytes()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((target, boundary)) = armed {
            anyhow::ensure!(
                u64::try_from(target)? == incarnation && super::fences::decode(&boundary)? == log,
                "armed recovery can publish only its exact target base"
            );
            anyhow::ensure!(
                snapshot_id.is_none_or(|id| id == owner.id().to_string()),
                "target archive identity differs from rebuild intent"
            );
        } else {
            anyhow::ensure!(
                !target_only,
                "new recovery base requires owned armed rebuild intent"
            );
        }
        Ok(())
    }

    fn plan_rebuild(&self, members: &[u8]) -> anyhow::Result<RebuildPlan> {
        let (_, _, scope) = self.frame_identity()?;
        let owner = self
            .frozen
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("rebuild requires all-owner native pause"))?;
        owner.check()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?)
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("native incarnation exhausted"))?
            .max(2)
            .max(
                self.inherited_incarnation_floor(shard)?
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("inherited incarnation exhausted"))?,
            );
        let incarnation = i64::try_from(incarnation)?;
        let witness = self
            .primary_witness()?
            .ok_or_else(|| anyhow::anyhow!("native rebuild has no qualified primary boundary"))?;
        self.db.execute(
            "INSERT OR IGNORE INTO rebuild_plans VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0)",
            params![
                shard,
                owner.id().as_bytes(),
                &scope,
                incarnation,
                &super::sources::log_bytes(witness.log),
                witness.hash.as_ref().map(|hash| hash.as_slice()),
                &crate::state::new_branch(crate::node::now_ms()).to_le_bytes(),
                members
            ],
        )?;
        let plan=self.db.query_row("SELECT owner,scope,incarnation,log,sha,branch,members FROM rebuild_plans WHERE shard=?1",params![shard],|row| {
            Ok((row.get::<_,Vec<u8>>(0)?,row.get::<_,Vec<u8>>(1)?,row.get::<_,i64>(2)?,row.get::<_,Vec<u8>>(3)?,
                row.get::<_,Option<Vec<u8>>>(4)?,row.get::<_,Vec<u8>>(5)?,row.get::<_,Vec<u8>>(6)?))
        })?;
        anyhow::ensure!(
            plan.0 == owner.id().as_bytes()
                && plan.1 == scope
                && plan.2 == incarnation
                && plan.3 == super::sources::log_bytes(witness.log)
                && plan.4.as_deref() == witness.hash.as_ref().map(|hash| hash.as_slice())
                && plan.6 == members,
            "conflicting native rebuild intent; explicit recovery required"
        );
        let branch = u64::from_le_bytes(
            plan.5
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid rebuild branch"))?,
        );
        anyhow::ensure!(branch != 0, "native rebuild branch must be nonzero");
        let (members, at_ms) = intent_members(members)?;
        Ok(RebuildPlan {
            owner: owner.id(),
            scope,
            incarnation: u64::try_from(plan.2)?,
            log: witness.log,
            hash: witness.hash,
            branch,
            members,
            at_ms,
        })
    }
}
