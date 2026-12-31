//! Explicit all-owner pause for native recovery. Not a timeout, an inferred
//! failed command or permission to forget queued roots. Drop/crash leaves a
//! durable pause; only an explicitly re-qualified resume can abort it.
use super::*;
use std::io::Read;
use std::os::unix::fs::MetadataExt;

struct Lease {
    file: File,
    path: PathBuf,
}
impl Lease {
    fn check(&self) -> anyhow::Result<()> {
        let held = self.file.metadata()?;
        let named = std::fs::symlink_metadata(&self.path)?;
        anyhow::ensure!(
            named.is_file() && (held.dev(), held.ino()) == (named.dev(), named.ino()),
            "native recovery lease replaced"
        );
        Ok(())
    }
}

// Every owned Gate/worker clone retains these kernel leases, just as a live
// CustodyOwner does. Cancellation of the original recovery caller cannot release it.
#[derive(Clone)]
pub(super) struct RecoveryOwner(std::sync::Arc<Owned>);
struct Owned {
    leases: Vec<Lease>,
    id: Uuid,
}
impl RecoveryOwner {
    pub(super) fn id(&self) -> Uuid {
        self.0.id
    }
    pub(super) fn check(&self) -> anyhow::Result<()> {
        for lease in &self.0.leases {
            lease.check()?;
        }
        Ok(())
    }
    pub(super) fn stamp(&self) -> anyhow::Result<[u8; 16]> {
        let meta = self
            .0
            .leases
            .first()
            .ok_or_else(|| anyhow::anyhow!("native recovery mutex absent"))?
            .file
            .metadata()?;
        let mut stamp = [0; 16];
        stamp[..8].copy_from_slice(&meta.dev().to_le_bytes());
        stamp[8..].copy_from_slice(&meta.ino().to_le_bytes());
        Ok(stamp)
    }
}

/// Linear recovery control. Only its private catalogue clones enter owned
/// I/O, preserving lease lifetime without holding Gate over encoding/reads.
pub(in crate::storage::custody) struct Frozen {
    pub(super) catalog: Catalog,
}
impl Frozen {
    pub(in crate::storage::custody) async fn resume_base(
        &self,
        store: &crate::store::Store,
        copy: crate::restore_points::SnapshotCopy,
    ) -> anyhow::Result<()> {
        super::super::publication::resume_base(&self.catalog, store, copy).await
    }
    /// Read the exact independently witnessed primary prefix while every live
    /// owner is fenced. This does not renew epochs, change membership, seed a
    /// node or resolve an ambiguous command. In particular its result is not a
    /// capability to activate the restored image as the old incarnation.
    pub(in crate::storage::custody) async fn restore_prefix(
        &self,
        raw: &crate::store::Store,
    ) -> anyhow::Result<crate::restore::Restored> {
        self.catalog.require_store(raw)?;
        let append = super::super::AppendCustody::new(self.catalog.clone());
        let before = append
            .primary_witness()
            .await?
            .ok_or_else(|| anyhow::anyhow!("native recovery has no qualified primary boundary"))?;
        let scope = self
            .catalog
            .scope
            .ok_or_else(|| anyhow::anyhow!("native recovery scope absent"))?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        // Owned backend/worker clones keep the native recovery mutex if this
        // caller is cancelled while a real read is still in progress.
        let store = super::super::backend::guarded(raw, &self.catalog)?;
        let restored = crate::restore::state_at_known_tip(
            &store,
            shard,
            crate::restore::ShippedTip {
                incarnation,
                last_index: before.log.index,
            },
        )
        .await?;
        anyhow::ensure!(
            restored.state.last_applied == Some(before.log),
            "native recovery boundary differs from independent primary witness"
        );
        anyhow::ensure!(
            append.primary_witness().await? == Some(before),
            "native recovery primary changed during replay"
        );
        Ok(restored)
    }

    /// A historical image is read under the same all-owner fence. Prove the
    /// independently witnessed newest prefix first (including a missing final
    /// WAL range), then release that state before allocating the older image.
    /// Cross-format activation requires an explicit forward-conversion contract;
    /// never silently downgrade a previously committed protocol here.
    pub(in crate::storage::custody) async fn restore_point(
        &self,
        raw: &crate::store::Store,
        at_ms: Option<i64>,
    ) -> anyhow::Result<crate::restore::Restored> {
        let newest = self.restore_prefix(raw).await?;
        let Some(at_ms) = at_ms else {
            return Ok(newest);
        };
        let source = (newest.state.incarnation, newest.last);
        let protocol = newest.state.active_protocol_version();
        let fences: std::collections::HashMap<_, _> = newest
            .state
            .sessions
            .iter()
            .map(|(id, session)| (*id, session.authority.fence))
            .collect();
        drop(newest);
        let view = super::super::backend::guarded(raw, &self.catalog)?;
        let shard = u32::from_le_bytes(
            self.catalog
                .scope
                .ok_or_else(|| anyhow::anyhow!("native recovery scope absent"))?[..4]
                .try_into()?,
        );
        let mut restored = crate::restore::state_at(&view, shard, Some(at_ms)).await?;
        anyhow::ensure!(
            restored.state.last_applied.is_some()
                && restored.state.incarnation == source.0
                && restored.last <= source.1
                && restored.state.clock_ms <= at_ms,
            "historical native point has no qualified source boundary"
        );
        super::historical_protocol::retain_committed(&mut restored.state, protocol)?;
        // Rewinding payloads must never rewind a still-witnessed execution
        // fence. The ordinary renewal checks overflow and adds FENCE_GAP.
        for (id, session) in &mut restored.state.sessions {
            if let Some(fence) = fences.get(id) {
                session.authority.fence = session.authority.fence.max(*fence);
            }
        }
        Ok(restored)
    }

    pub(in crate::storage::custody) async fn abort(self) -> anyhow::Result<()> {
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let mut gate=gate;
            let owner=self.catalog.frozen.as_ref().ok_or_else(||anyhow::anyhow!("native recovery owner absent"))?;
            owner.check()?;
            let (_,_,scope)=gate.frame_identity()?;
            let shard=u32::from_le_bytes(scope[..4].try_into()?);
            let armed:bool=gate.db.query_row("SELECT EXISTS(SELECT 1 FROM rebuild_plans WHERE shard=?1 AND phase<>0)",params![shard],|row|row.get(0))?;
            anyhow::ensure!(!armed,"native rebuild is armed; explicit completion/recovery required, not thaw");
            let tx=gate.db.transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM rebuild_plans WHERE shard=?1 AND phase=0",params![shard])?;
            anyhow::ensure!(tx.execute("UPDATE streams SET frozen=NULL,frozen_lock=NULL WHERE shard=?1 AND frozen=?2 AND frozen_lock=?3",
                params![shard,owner.id().as_bytes(),&owner.stamp()?])?==1, "native recovery fence changed");
            tx.commit()?;
            Ok::<_,anyhow::Error>(())
        }).await?
    }
}
impl Catalog {
    pub(in crate::storage::custody) async fn freeze(&self) -> anyhow::Result<Frozen> {
        anyhow::ensure!(
            self.owner.is_none() && self.frozen.is_none(),
            "freeze requires an unowned native scope"
        );
        let gate = self.acquire().await?;
        let catalog = self.clone();
        tokio::task::spawn_blocking(move || {
            let (_, _, scope) = gate.frame_identity()?;
            let shard = u32::from_le_bytes(scope[..4].try_into()?);
            let mut catalog = catalog;
            let leases = gate.freeze_owners(shard, true)?;
            let id = Uuid::new_v4();
            let owner = RecoveryOwner(std::sync::Arc::new(Owned { leases, id }));
            anyhow::ensure!(
                gate.db.execute(
                    "UPDATE streams SET frozen=?2,frozen_lock=?3 WHERE shard=?1 AND frozen IS NULL",
                    params![shard, id.as_bytes(), &owner.stamp()?]
                )? == 1,
                "native stream absent or already frozen"
            );
            catalog.frozen = Some(owner);
            Ok::<_, anyhow::Error>(Frozen { catalog })
        })
        .await?
    }

    /// Reopen only after reacquiring the same bounded all-owner/native lease
    /// proof. An ordinary open never guesses that a crashed restore finished.
    pub(in crate::storage::custody) async fn resume_frozen(&self) -> anyhow::Result<Frozen> {
        anyhow::ensure!(
            self.owner.is_none() && self.frozen.is_none(),
            "resume requires an unowned native scope"
        );
        let scope = self
            .scope
            .ok_or_else(|| anyhow::anyhow!("native recovery has no scope"))?;
        let mut raw = self.clone();
        raw.scope = None;
        let gate = raw.acquire().await?;
        let catalog = self.clone();
        tokio::task::spawn_blocking(move || {
            let shard = u32::from_le_bytes(scope[..4].try_into()?);
            let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
            let (active, bytes, stamp): (i64, Option<Vec<u8>>, Option<Vec<u8>>) =
                gate.db.query_row(
                    "SELECT incarnation,frozen,frozen_lock FROM streams WHERE shard=?1",
                    params![shard],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
            anyhow::ensure!(
                u64::try_from(active) == Ok(incarnation),
                "native recovery stream changed"
            );
            let id = Uuid::from_slice(
                &bytes.ok_or_else(|| anyhow::anyhow!("native stream is not frozen"))?,
            )?;
            let leases = gate.freeze_owners(shard, false)?;
            let owner = RecoveryOwner(std::sync::Arc::new(Owned { leases, id }));
            anyhow::ensure!(
                stamp.as_deref() == Some(owner.stamp()?.as_slice()),
                "recorded native recovery mutex replaced; no implicit repair"
            );
            let mut catalog = catalog;
            catalog.frozen = Some(owner);
            Ok::<_, anyhow::Error>(Frozen { catalog })
        })
        .await?
    }
}

impl Gate {
    fn freeze_owners(&self, shard: u32, create_mutex: bool) -> anyhow::Result<Vec<Lease>> {
        self.anchors.check(&self.directory)?;
        let directory = self.directory.join("actors");
        let parent = File::open(&directory)?;
        let device = parent.metadata()?.dev();
        let mutex = directory.join(format!("{shard}-recovery.lock"));
        let leases = vec![lock(&mutex, device, create_mutex)?];
        let recorded = self.actor_inventory(shard)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut count = 0;
        for entry in std::fs::read_dir(&directory)? {
            count += 1;
            anyhow::ensure!(
                count <= super::actor_slots::MAX_SLOTS,
                "native actor inventory exceeds recovery bound"
            );
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("unknown native actor entry"))?;
            let (group, tail) = name
                .split_once('-')
                .ok_or_else(|| anyhow::anyhow!("unknown native actor entry"))?;
            let group: u32 = group
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid native actor scope"))?;
            if tail == "recovery.lock" {
                anyhow::ensure!(
                    name == format!("{group}-recovery.lock"),
                    "noncanonical recovery slot"
                );
                if group == shard {
                    leases[0].check()?;
                }
                continue;
            }
            let node: u64 = tail
                .strip_suffix(".lease")
                .unwrap_or("")
                .parse()
                .map_err(|_| anyhow::anyhow!("unknown native actor entry"))?;
            anyhow::ensure!(
                node > 0 && name == format!("{group}-{node}.lease"),
                "noncanonical native actor entry"
            );
            if group != shard {
                continue;
            }
            let expected = recorded
                .get(&node)
                .ok_or_else(|| anyhow::anyhow!("actor file absent from native census"))?;
            let lease = lock(&entry.path(), device, false)?;
            seen.insert(node);
            if let Some(expected) = expected {
                anyhow::ensure!(
                    super::actor_slots::stamp(&lease.file)? == *expected,
                    "recorded actor inode replaced; all-owner proof unavailable"
                );
                let mut bytes = Vec::new();
                (&lease.file)
                    .take((CustodyToken::MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                let token = CustodyToken::decode(&bytes)?;
                let (logical, epoch, native, scope, owner) = token.local_identity();
                anyhow::ensure!(
                    (logical, epoch) == self.identity()?
                        && native == self.anchors.fingerprint()
                        && u32::from_le_bytes(scope[..4].try_into()?) == shard
                        && owner == node
                        && token.slot() == name,
                    "unqualified native actor slot"
                );
            } else {
                anyhow::ensure!(
                    lease.file.metadata()?.len() == 0,
                    "unreturned actor reservation has unknown body"
                );
            }
            // Gate remains held until the pause commits. CustodyOwner creation also
            // requires Gate, so this checked slot cannot gain a new owner in
            // between. Keep only the recovery mutex, not thousands of FDs.
            lease.check()?;
        }
        anyhow::ensure!(
            recorded
                .iter()
                .all(|(node, stamp)| stamp.is_none() || seen.contains(node)),
            "recorded native actor slot missing from complete inventory"
        );
        parent.sync_all()?;
        for lease in &leases {
            lease.check()?;
        }
        Ok(leases)
    }
}
fn lock(path: &Path, device: u64, create: bool) -> anyhow::Result<Lease> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file()
            && meta.dev() == device
            && meta.mode() & 0o077 == 0
            && meta.len() <= CustodyToken::MAX_BYTES as u64,
        "unqualified native recovery lease"
    );
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            anyhow::bail!("live native owner blocks recovery")
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    file.sync_all()?;
    let lease = Lease {
        file,
        path: path.to_owned(),
    };
    lease.check()?;
    Ok(lease)
}

#[cfg(test)]
mod tests;
