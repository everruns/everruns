//! Actual local append boundary, not an after-the-fact receipt. Default WALs
//! do not enable it; complete activation/selection qualification is separate.
use super::catalog::Catalog;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrimaryWitness {
    pub log: crate::types::LogId,
    pub hash: Option<[u8; 32]>,
}

#[derive(Clone)]
pub(crate) struct AppendCustody {
    catalog: Catalog,
}
impl AppendCustody {
    pub(super) async fn catalog_for(
        &self,
        store: &crate::store::Store,
        shard: u32,
        incarnation: u64,
    ) -> anyhow::Result<Catalog> {
        let gate = self.catalog.acquire().await?;
        let store = store.clone();
        tokio::task::spawn_blocking(move || {
            gate.require_store(&store)?;
            gate.verify_scope(shard, incarnation)?;
            gate.require_live_writes()
        })
        .await??;
        Ok(self.catalog.clone())
    }
    pub(crate) async fn primary_witness(&self) -> anyhow::Result<Option<PrimaryWitness>> {
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.primary_witness()).await?
    }
    pub(crate) fn checkpoints(
        &self,
        store: crate::store::Store,
    ) -> anyhow::Result<super::Checkpoints> {
        super::Checkpoints::new(self.catalog.clone(), store)
    }
    pub(crate) fn actor(&self) -> Option<&super::CustodyOwner> {
        self.catalog.owner()
    }
    pub(super) fn new(catalog: Catalog) -> Self {
        Self { catalog }
    }
    pub(crate) fn producer(
        &self,
        store: crate::store::Store,
        raft: crate::types::Raft,
        owner: tokio::runtime::Handle,
    ) -> super::Producer {
        super::Producer::new(self.catalog.clone(), store, raft, owner)
    }
    pub(crate) fn validate(&self, entries: &[crate::types::Entry]) -> std::io::Result<()> {
        self.catalog
            .gate()
            .and_then(|gate| gate.bind_entries(entries))
            .map_err(std::io::Error::other)
    }

    pub(crate) async fn primary_tip(
        &self,
        store: &crate::store::Store,
        shard: u32,
        inc: u64,
    ) -> anyhow::Result<Option<u64>> {
        let gate = self.catalog.acquire().await?;
        let store = store.clone();
        tokio::task::spawn_blocking(move || {
            gate.require_store(&store)?;
            gate.verify_scope(shard, inc)?;
            gate.primary_tip()
        })
        .await?
    }

    pub(crate) async fn covers_base(
        &self,
        store: &crate::store::Store,
        shard: u32,
        inc: u64,
        index: u64,
    ) -> anyhow::Result<bool> {
        let gate = self.catalog.acquire().await?;
        let store = store.clone();
        tokio::task::spawn_blocking(move || {
            gate.require_store(&store)?;
            gate.verify_scope(shard, inc)?;
            gate.covers_base(index)
        })
        .await?
    }

    /// Called only by Shipper after reading its applied prefix from the same
    /// guarded WAL. A linked file or pending source cannot advance progress.
    pub(crate) async fn publish(
        &self,
        store: &crate::store::Store,
        shard: u32,
        inc: u64,
        entries: Vec<crate::types::Entry>,
    ) -> anyhow::Result<()> {
        let first = entries
            .first()
            .ok_or_else(|| anyhow::anyhow!("empty shipment"))?
            .log_id
            .index;
        let last = entries
            .last()
            .ok_or_else(|| anyhow::anyhow!("empty shipment"))?
            .log_id
            .index;
        let name = super::relative(store, &store.log_key(shard, inc, first, last))?;
        super::publication::log(&self.catalog, store, shard, inc, entries).await?;
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.complete_source(&name, crate::node::now_ms()))
            .await??;
        Ok(())
    }

    /// A checkpoint is local durability, not proof that primary recovery can
    /// bridge it. Wait outside the WAL I/O mutex and the store Gate so shipping
    /// can catch up. Cancellation leaves the original local log intact.
    pub(crate) async fn wait_primary(&self, through: crate::types::LogId) -> std::io::Result<()> {
        loop {
            let gate = self
                .catalog
                .acquire()
                .await
                .map_err(std::io::Error::other)?;
            let ready = tokio::task::spawn_blocking(move || gate.durable_through(through))
                .await
                .map_err(std::io::Error::other)?
                .map_err(std::io::Error::other)?;
            if ready {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}
