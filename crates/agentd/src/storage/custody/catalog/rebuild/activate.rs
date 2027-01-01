//! One atomic storage-generation handoff, only from the unforgeable seeded
//! result. Does not start a process, register a fleet or claim serving health.
use super::{
    seed::{SeededRebuild, check_cache},
    *,
};
use crate::storage::custody::objects::LocalObjects;

pub(in crate::storage::custody) struct ActivatedRebuild {
    pub catalog: Catalog,
    pub plan: RebuildPlan,
    pub copy: SnapshotCopy,
    pub seeded: usize,
}
impl SeededRebuild {
    pub(in crate::storage::custody) async fn activate(self) -> anyhow::Result<ActivatedRebuild> {
        let Self { prepared, caches } = self;
        tokio::task::spawn_blocking(move || {
            let plan=prepared.plan.clone();
            let copy=prepared.copy.clone();
            let raw=&prepared.raw;
            let mut gate=prepared.target.gate()?;
            gate.verify_rebuild(&plan)?;
            let (_,_,target_scope)=gate.frame_identity()?;
            let shard=u32::from_le_bytes(plan.scope[..4].try_into()?);
            anyhow::ensure!(target_scope[..4]==plan.scope[..4] && u64::from_le_bytes(target_scope[4..].try_into()?)==plan.incarnation,
                "native activation target scope differs");
            anyhow::ensure!(caches.len()==plan.members.len() && caches.iter().map(|cache|cache.node).eq(plan.members.keys().copied()),
                "native activation lacks every verified seed");
            for cache in &caches {check_cache(cache)?;}
            let base=gate.recovery_base(raw,&copy)?;
            gate.require_recovery_base_write(base.log,false,Some(&plan.owner.to_string()))?;
            let selected:bool=gate.db.query_row("SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1 AND sha256=?2 AND scope=?3 AND log=?4 AND live=1 AND stored=?5)",
                params![&base.ticket.name,&base.ticket.sha256,&target_scope,&super::super::sources::log_bytes(plan.log),copy.stored_ms],|row|row.get(0))?;
            anyhow::ensure!(selected,"native activation requires verified durable selected target");
            let local=LocalObjects::open(raw)?;
            anyhow::ensure!(local.durable(&base.ticket.name)?.modified_ms()?==copy.stored_ms,"native activation archive stamp differs");
            local.durable(&super::super::super::relative(raw,&raw.pack_refs_key(shard,&copy.key))?)?;
            let source_time:Option<i64>=gate.db.query_row("SELECT max(stored) FROM sources WHERE scope=?1 AND live=1",params![&plan.scope],|row|row.get(0))?;
            let base_time:Option<i64>=gate.db.query_row("SELECT max(stored) FROM bases WHERE scope=?1 AND live=1",params![&plan.scope],|row|row.get(0))?;
            let closed=crate::node::now_ms().max(copy.stored_ms).max(source_time.unwrap_or(i64::MIN)).max(base_time.unwrap_or(i64::MIN));
            let owner=gate.frozen.as_ref().ok_or_else(||anyhow::anyhow!("native activation owner absent"))?;
            let stamp=owner.stamp()?;
            let members=serde_json::to_vec(&plan.members.keys().copied().collect::<Vec<_>>())?;
            // Before activation, the target can contain only this owned
            // rebuild's provisional bases, never live commands or WAL.
            let marker=format!("-{}_zstd1_",plan.owner.to_string().replace('-',"_"));
            let foreign:bool=gate.db.query_row("SELECT EXISTS(SELECT 1 FROM intents WHERE scope=?1) OR EXISTS(SELECT 1 FROM sources WHERE scope=?1) OR EXISTS(SELECT 1 FROM bases WHERE scope=?1 AND (log<>?2 OR idx<>?3 OR instr(name,?4)=0 OR live=2))",
                params![&target_scope,&super::super::sources::log_bytes(plan.log),i64::try_from(plan.log.index)?,&marker],|row|row.get(0))?;
            anyhow::ensure!(!foreign,"native activation target contains history outside its owned rebuild");
            let tx=gate.db.transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
            if let Some(at) = plan.at_ms {
                // The active receipt must retain the exact request after the
                // provisional plan is deleted. Old catalogues/ordinary newest
                // recovery need no schema or default behavior change.
                tx.execute_batch("CREATE TABLE IF NOT EXISTS recovery_points(owner BLOB PRIMARY KEY CHECK(length(owner)=16),at_ms INTEGER NOT NULL);")?;
                tx.execute("INSERT INTO recovery_points VALUES(?1,?2)",params![plan.owner.as_bytes(),at])?;
            }
            tx.execute("INSERT INTO closed_scopes(scope,shard,successor,owner,tip,base,sha,bytes,closed_ms,expired,excluded_partial) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,0,?10)",
                params![&plan.scope,shard,&target_scope,plan.owner.as_bytes(),&super::super::sources::log_bytes(plan.log),&base.ticket.name,&base.ticket.sha256,i64::try_from(base.bytes)?,closed,prepared.excluded_partial_assemblies.map(i64::try_from).transpose()?])?;
            anyhow::ensure!(tx.execute("UPDATE streams SET incarnation=?2,members=?3,initialized=1,frozen=NULL,frozen_lock=NULL WHERE shard=?1 AND incarnation=?4 AND frozen=?5 AND frozen_lock=?6",
                params![shard,i64::try_from(plan.incarnation)?,&members,i64::try_from(u64::from_le_bytes(plan.scope[4..].try_into()?))?,plan.owner.as_bytes(),&stamp])?==1,
                "native activation source fence changed");
            anyhow::ensure!(tx.execute("DELETE FROM rebuild_plans WHERE shard=?1 AND owner=?2 AND phase=1",params![shard,plan.owner.as_bytes()])?==1,"native activation intent changed");
            tx.commit()?;
            let directory=gate.directory.clone();
            drop(gate);
            let seeded=caches.len();
            // No file writes after commit. Release cache/recovery leases only
            // after their durable generation boundary; a cancelled caller must
            // inspect this receipt instead of dispatching another rebuild.
            drop(caches);
            drop(prepared);
            let catalog=Catalog::open(&directory)?.scoped(shard,plan.incarnation);
            Ok(ActivatedRebuild {catalog,plan,copy,seeded})
        }).await?
    }
}
