//! Typed, inductive feed/index publication. Each completed page proves its
//! own bounded packs plus a previously completed prefix; admission never
//! scans an entire historical chain and an early pin is never Ready.
use super::{catalog::Catalog, objects::LocalObjects};
use crate::store::Store;

#[derive(Clone)]
pub(super) struct Claim {
    pub digest: String,
    pub incarnation: u64,
    pub start: (u64, u32),
    pub through: (u64, u32),
}
pub(super) fn key(digest: &str, index: bool) -> anyhow::Result<String> {
    anyhow::ensure!(
        crate::event_custody::valid_hash(digest),
        "invalid native feed metadata digest"
    );
    let family = if index {
        "event-custody-index"
    } else {
        "event-custody"
    };
    Ok(format!("{family}/{digest}.json"))
}

pub(super) async fn put(
    catalog: &Catalog,
    store: &Store,
    name: String,
    bytes: Vec<u8>,
) -> anyhow::Result<bool> {
    let (name, bytes, source, sha) = crate::storage::read_cpu::spawn(move || {
        let source = crate::event_custody::native::descriptor(&name, &bytes)?;
        let digest = name
            .rsplit('/')
            .next()
            .and_then(|leaf| leaf.strip_suffix(".json"))
            .ok_or_else(|| anyhow::anyhow!("invalid native metadata key"))?;
        let sha: [u8; 32] = hex::decode(digest)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid native metadata digest"))?;
        Ok((name, bytes, source, sha))
    })
    .await?;
    let gate = catalog.acquire().await?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        if gate.indirect_visible(&name)? {
            gate.require_indirect(&store, &name)?;
            return Ok(false);
        }
        gate.stage_indirect(&store, &name, &bytes, sha, source)?;
        LocalObjects::open(&store)?.publish(&gate, &name, &bytes.into(), sha)?;
        gate.indirect_live(&name, sha)?;
        Ok(true)
    })
    .await?
}

#[cfg(test)]
mod tests;
