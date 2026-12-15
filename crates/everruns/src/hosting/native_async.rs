//! Protocol checkpoints live in the session authority and inherit its epoch.
//! A second owner within a live activation is refused; a new epoch can recover.
use super::*;
use everruns_contracts::error::AgentLoopError;
use everruns_contracts::native_async::NativeAsyncCheckpoint;
use everruns_core::native_async_store::{
    MAX_NATIVE_ASYNC_CHECKPOINT_BYTES, NATIVE_ASYNC_LEASE_SECONDS, NativeAsyncLease,
    NativeAsyncStore,
};
use std::collections::HashMap;

pub(super) struct EpochNativeAsyncStore {
    epoch: Arc<dyn SessionEpoch>,
    session: SessionId,
    org_id: i64,
    owners: tokio::sync::Mutex<HashMap<TurnId, (uuid::Uuid, std::time::Instant)>>,
}

impl EpochNativeAsyncStore {
    pub(super) fn new(epoch: Arc<dyn SessionEpoch>, session: SessionId, org_id: i64) -> Self {
        Self {
            epoch,
            session,
            org_id,
            owners: Default::default(),
        }
    }
    fn key(lease: NativeAsyncLease) -> String {
        format!("native_async/{}", lease.turn_id)
    }
    // THREAT[TM-TOOL-040]: cached reads never substitute for a live authority epoch.
    async fn prove_owner(&self, lease: NativeAsyncLease, released: bool) -> Result<()> {
        self.epoch
            .commit(
                &format!("native_async_owner/{}", lease.turn_id),
                serde_json::json!({"owner":lease.owner,"released":released}),
                false,
            )
            .await
            .map(|_| ())
    }
    fn check(
        &self,
        lease: NativeAsyncLease,
        owners: &HashMap<TurnId, (uuid::Uuid, std::time::Instant)>,
    ) -> Result<()> {
        if lease.session_id != self.session
            || lease.org_id != self.org_id
            || !owners.get(&lease.turn_id).is_some_and(|(owner, renewed)| {
                *owner == lease.owner
                    && renewed.elapsed().as_secs() < NATIVE_ASYNC_LEASE_SECONDS as u64
            })
        {
            return Err(AgentLoopError::store("native async ownership fence lost"));
        }
        Ok(())
    }
    async fn checkpoint(&self, lease: NativeAsyncLease) -> Result<NativeAsyncCheckpoint> {
        self.epoch
            .record(&Self::key(lease))
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map(|value| value.unwrap_or_default())
            .map_err(|error| AgentLoopError::store(error.to_string()))
    }
}

#[async_trait]
impl NativeAsyncStore for EpochNativeAsyncStore {
    async fn acquire(&self, lease: NativeAsyncLease) -> Result<NativeAsyncCheckpoint> {
        let mut owners = self.owners.lock().await;
        if lease.session_id != self.session || lease.org_id != self.org_id {
            return Err(AgentLoopError::store("native async session mismatch"));
        }
        if owners.get(&lease.turn_id).is_some_and(|(owner, renewed)| {
            *owner != lease.owner && renewed.elapsed().as_secs() < NATIVE_ASYNC_LEASE_SECONDS as u64
        }) {
            return Err(AgentLoopError::store("native async journal already owned"));
        }
        let state = self.checkpoint(lease).await?;
        // The authority, rather than a cached read, proves the epoch is live.
        self.prove_owner(lease, false).await?;
        owners.insert(lease.turn_id, (lease.owner, std::time::Instant::now()));
        Ok(state)
    }
    async fn load(&self, lease: NativeAsyncLease) -> Result<NativeAsyncCheckpoint> {
        let owners = self.owners.lock().await;
        self.check(lease, &owners)?;
        let state = self.checkpoint(lease).await?;
        self.prove_owner(lease, false).await?;
        Ok(state)
    }
    async fn renew(&self, lease: NativeAsyncLease) -> Result<()> {
        let mut owners = self.owners.lock().await;
        self.check(lease, &owners)?;
        self.prove_owner(lease, false).await?;
        owners.insert(lease.turn_id, (lease.owner, std::time::Instant::now()));
        Ok(())
    }
    async fn save(&self, lease: NativeAsyncLease, state: &NativeAsyncCheckpoint) -> Result<()> {
        let mut owners = self.owners.lock().await;
        self.check(lease, &owners)?;
        if serde_json::to_vec(state)
            .map_err(|e| AgentLoopError::store(e.to_string()))?
            .len()
            > MAX_NATIVE_ASYNC_CHECKPOINT_BYTES
        {
            return Err(AgentLoopError::store("native async checkpoint too large"));
        }
        self.epoch
            .commit(
                &Self::key(lease),
                serde_json::to_value(state).map_err(|e| AgentLoopError::store(e.to_string()))?,
                false,
            )
            .await?;
        owners.insert(lease.turn_id, (lease.owner, std::time::Instant::now()));
        Ok(())
    }
    async fn release(&self, lease: NativeAsyncLease) -> Result<()> {
        let mut owners = self.owners.lock().await;
        self.check(lease, &owners)?;
        // Prove liveness even when release follows a quiet model response.
        self.prove_owner(lease, true).await?;
        owners.remove(&lease.turn_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::hosting::spi::actor::ActorFence;
    use std::time::Duration;

    async fn conformance(profile: &impl SessionHosting) {
        let session = SessionId::new();
        profile
            .create(
                session,
                &SessionBinding {
                    framework: 1,
                    behavior: AgentBuild::new("async-journal", "v1"),
                    harness: None,
                    environment: None,
                    metadata: Value::Null,
                },
            )
            .await
            .unwrap();
        profile
            .admit(session, RuntimeMessage::user("start"), false)
            .await
            .unwrap();
        let activation = profile
            .claim(session, "async-first", Duration::from_secs(30))
            .await
            .unwrap()
            .unwrap();
        activation.epoch.observe_fence(&ActorFence::new(
            session,
            "async-first",
            activation.actor.fence,
        ));
        let store = EpochNativeAsyncStore::new(activation.epoch.clone(), session, 1);
        let lease = NativeAsyncLease {
            org_id: 1,
            session_id: session,
            turn_id: TurnId::new(),
            owner: uuid::Uuid::new_v4(),
        };
        let mut checkpoint = store.acquire(lease).await.unwrap();
        checkpoint.tool_results = Some(serde_json::json!({"transcript":"retained"}));
        store.save(lease, &checkpoint).await.unwrap();
        let competing = NativeAsyncLease {
            owner: uuid::Uuid::new_v4(),
            ..lease
        };
        assert!(store.acquire(competing).await.is_err());
        let other_tenant = NativeAsyncLease { org_id: 2, ..lease };
        assert!(store.acquire(other_tenant).await.is_err());
        assert!(store.load(other_tenant).await.is_err());
        assert!(store.save(other_tenant, &checkpoint).await.is_err());
        assert!(store.renew(other_tenant).await.is_err());
        assert!(store.release(other_tenant).await.is_err());
        assert!(
            store
                .load(NativeAsyncLease {
                    session_id: SessionId::new(),
                    ..lease
                })
                .await
                .is_err()
        );
        activation
            .epoch
            .actor_store()
            .release_actor(
                session,
                "async-first",
                activation.actor.fence,
                activation.actor.consumed_seq,
            )
            .await
            .unwrap();
        let replacement = profile
            .claim(session, "async-next", Duration::from_secs(30))
            .await
            .unwrap()
            .unwrap();
        replacement.epoch.observe_fence(&ActorFence::new(
            session,
            "async-next",
            replacement.actor.fence,
        ));
        assert!(store.load(lease).await.is_err());
        assert!(store.save(lease, &checkpoint).await.is_err());
        assert!(store.renew(lease).await.is_err());
        assert!(store.release(lease).await.is_err());
        let next = EpochNativeAsyncStore::new(replacement.epoch, session, 1);
        assert_eq!(next.acquire(competing).await.unwrap(), checkpoint);
        next.release(competing).await.unwrap();
        assert!(next.load(competing).await.is_err());
    }

    #[tokio::test]
    async fn memory_journal_is_scoped_and_epoch_fenced() {
        conformance(&super::super::memory::MemoryHosting::default()).await;
    }

    #[cfg(feature = "local")]
    #[tokio::test]
    async fn sqlite_journal_is_scoped_and_epoch_fenced() {
        let directory = tempfile::tempdir().unwrap();
        conformance(
            &super::super::SqliteHosting::open(directory.path().join("authority.db")).unwrap(),
        )
        .await;
    }
}
