//! Guarded rebuild-base writer. A linear prepared result must verify every
//! fresh seed before the atomic generation handoff; it is not process readiness.
use super::{freezing::Frozen, recovery_plan::RebuildPlan, *};
use crate::{restore_points::SnapshotCopy, store::Store};
use object_store::ObjectStoreExt;
use std::collections::BTreeMap;
mod activate;
#[cfg(test)]
mod fixture;
mod seed;
pub(in crate::storage::custody) use seed::SeededRebuild;
pub(in crate::storage::custody) use seed::{
    verify_unstarted_legacy_cache, verify_unstarted_rebuild_cache,
};

pub(in crate::storage::custody) struct PreparedRebuild {
    _frozen: Frozen,
    target: Catalog,
    raw: Store,
    pub plan: RebuildPlan,
    pub copy: SnapshotCopy,
    pub excluded_partial_assemblies: Option<usize>,
}
impl PreparedRebuild {
    pub(in crate::storage::custody) async fn preview(
        &self,
    ) -> anyhow::Result<crate::restore::Restored> {
        let store = super::super::backend::guarded(&self.raw, &self.target)?;
        crate::restore::state_at_known_tip(
            &store,
            u32::from_le_bytes(self.plan.scope[..4].try_into()?),
            crate::restore::ShippedTip {
                incarnation: self.plan.incarnation,
                last_index: self.plan.log.index,
            },
        )
        .await
    }
}
impl Frozen {
    pub(in crate::storage::custody) async fn prepare_rebuild(
        self,
        raw: &Store,
        members: &BTreeMap<u64, String>,
        max_body_bytes: u64,
    ) -> anyhow::Result<PreparedRebuild> {
        self.prepare_rebuild_at(raw, members, max_body_bytes, None)
            .await
    }
    pub(in crate::storage::custody) async fn prepare_rebuild_at(
        self,
        raw: &Store,
        members: &BTreeMap<u64, String>,
        max_body_bytes: u64,
        at_ms: Option<i64>,
    ) -> anyhow::Result<PreparedRebuild> {
        anyhow::ensure!(
            (1..=(16u64 << 30) - (64 << 10)).contains(&max_body_bytes),
            "native recovery snapshot byte budget outside reader bound"
        );
        self.catalog.require_store(raw)?;
        let plan = match at_ms {
            Some(at) => self.plan_rebuild_at(members, Some(at)).await?,
            None => self.plan_rebuild(members).await?,
        };
        let armed = self.rebuild_armed(&plan).await?;
        if armed {
            let target = self.target_catalog(&plan).await?;
            if let Some(copy) = linked_base(&target, raw, &plan).await? {
                return Ok(PreparedRebuild {
                    _frozen: self,
                    target,
                    raw: raw.clone(),
                    plan,
                    copy,
                    excluded_partial_assemblies: None,
                });
            }
        }
        let mut restored = self.restore_point(raw, at_ms).await?;
        anyhow::ensure!(
            restored.state.sessions.values().all(|session| session
                .authority
                .fence
                .checked_add(crate::restore::FENCE_GAP)
                .is_some()),
            "native rebuild authority fence exhausted"
        );
        if !armed {
            self.arm_rebuild(&plan).await?;
        }
        let target = self.target_catalog(&plan).await?;
        let excluded = restored.state.parts.len();
        // The old scope and all its historical/ambiguous roots remain paused
        // and intact. A new incarnation must not continue a partial command
        // bound to the previous scope. Only the later qualified handoff may
        // close it; this writer never reports an old command as failed.
        restored.state.parts.clear();
        crate::restore::renew_with_branch(&mut restored.state, plan.incarnation, plan.branch);
        restored.state.membership = plan.membership();
        restored.state.last_applied = Some(plan.log);
        restored.state.share_definitions();
        let meta = crate::sm::Meta {
            last_log_id: Some(plan.log),
            last_membership: restored.state.membership.clone(),
            snapshot_id: plan.owner.to_string(),
        };
        let shard = u32::from_le_bytes(plan.scope[..4].try_into()?);
        let writer = target.clone();
        let store = raw.clone();
        let captured = tokio::task::spawn_blocking(move || {
            let gate = writer.gate()?;
            let root = File::open(store.local_root()?)?;
            gate.require_root_file(&root)?;
            // Input scratch + conservative compressed-output bound + metadata
            // reserve. No second full-state buffer or new staging namespace.
            let required = max_body_bytes
                .checked_mul(3)
                .and_then(|bytes| bytes.checked_add(1 << 30))
                .ok_or_else(|| anyhow::anyhow!("native rebuild capacity bound overflow"))?;
            anyhow::ensure!(
                super::super::filesystem::free_bytes(&root)? >= required,
                "native rebuild scratch capacity below conservative preflight bound"
            );
            let context = super::super::snapshot::prepare(
                &gate,
                shard,
                &restored.state,
                65_536,
                4096,
                64 << 20,
            )?;
            let result = context.write_scratch(gate, &meta, max_body_bytes);
            // Keep the actual recovery mutex through the owned encoder, even
            // after its original async caller is cancelled.
            drop(restored);
            drop(writer);
            result
        })
        .await??;
        let copy = super::super::publication::snapshot(&target, raw, captured).await?;
        Ok(PreparedRebuild {
            _frozen: self,
            target,
            raw: raw.clone(),
            plan,
            copy,
            excluded_partial_assemblies: Some(excluded),
        })
    }
}

async fn linked_base(
    target: &Catalog,
    raw: &Store,
    plan: &RebuildPlan,
) -> anyhow::Result<Option<SnapshotCopy>> {
    let gate = target.acquire().await?;
    let boundary = plan.log;
    let candidates=tokio::task::spawn_blocking(move || {
        let scope=gate.frame_identity()?.2;
        let mut query=gate.db.prepare("SELECT name,clock,live FROM bases WHERE scope=?1 AND idx=?2 AND log=?3 AND live IN(0,1) ORDER BY live DESC,name LIMIT 16")?;
        Ok::<_,anyhow::Error>(query.query_map(params![&scope,i64::try_from(boundary.index)?,&super::sources::log_bytes(boundary)],
            |row|Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?)))?.collect::<Result<Vec<_>,_>>()?)
    }).await??;
    for (name, clock, phase) in candidates {
        let key = raw.key(&name);
        let meta = match raw.inner.head(&key).await {
            Ok(meta) => meta,
            Err(object_store::Error::NotFound { .. }) if phase == 0 => continue,
            Err(error) => return Err(error.into()),
        };
        let copy = SnapshotCopy {
            inc: plan.incarnation,
            index: plan.log.index,
            clock_ms: clock,
            stored_ms: meta.last_modified.timestamp_millis(),
            key,
        };
        super::super::publication::resume_base(target, raw, copy.clone()).await?;
        return Ok(Some(copy));
    }
    Ok(None)
}
