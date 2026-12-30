//! Pin-before-publication participates in the same native collector fence.
//! Feed pinning is intentionally allowed before its future pack is uploaded;
//! a pin is not evidence that the final feed manifest/Ready exists.
use super::{catalog::Catalog, objects::LocalObjects};
use crate::{packs::PackId, store::Store};
use serde::de::{SeqAccess, Visitor};
use sha2::{Digest, Sha256};

pub(super) const MAX_BYTES: usize = 4 << 20;
pub(super) const MAX_REFS: usize = 65_536;

pub(super) fn kind(name: &str) -> anyhow::Result<i64> {
    let parts: Vec<_> = name.split('/').collect();
    let kind = match parts.as_slice() {
        ["packs-pinned", stamp] => {
            let stamp = stamp
                .strip_suffix(".json")
                .ok_or_else(|| anyhow::anyhow!("noncanonical timed pin"))?;
            anyhow::ensure!(
                stamp
                    .parse::<u64>()
                    .map_err(|_| anyhow::anyhow!("invalid timed pin identity"))?
                    .to_string()
                    == stamp,
                "noncanonical timed pin"
            );
            0
        }
        ["history-custody", session, pack] => {
            let id: everruns_contracts::typed_id::SessionId = session
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid history pin identity"))?;
            anyhow::ensure!(id.to_string() == *session, "noncanonical history pin");
            let pack = pack
                .strip_suffix(".json")
                .ok_or_else(|| anyhow::anyhow!("noncanonical history pin"))?;
            let _: PackId = serde_json::from_value(serde_json::Value::String(pack.into()))
                .map_err(|_| anyhow::anyhow!("invalid history pin identity"))?;
            1
        }
        ["feed-custody", digest] => {
            let digest = digest.strip_suffix(".json").unwrap_or("");
            anyhow::ensure!(
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "noncanonical feed pin"
            );
            2
        }
        _ => anyhow::bail!("unknown native pin family"),
    };
    Ok(kind)
}

pub(super) fn refs(bytes: &[u8]) -> anyhow::Result<Vec<PackId>> {
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "pin byte budget exceeded");
    struct Packs;
    impl<'de> Visitor<'de> for Packs {
        type Value = Vec<PackId>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bounded pack references")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut refs = Vec::new();
            while let Some(pack) = seq.next_element::<PackId>()? {
                if refs.len() == MAX_REFS {
                    return Err(serde::de::Error::custom("pin reference budget exceeded"));
                }
                refs.push(pack);
            }
            Ok(refs)
        }
    }
    let mut input = serde_json::Deserializer::from_slice(bytes);
    let result = serde::de::Deserializer::deserialize_seq(&mut input, Packs)
        .map_err(|_| anyhow::anyhow!("invalid or oversized pin references"))?;
    input
        .end()
        .map_err(|_| anyhow::anyhow!("trailing pin metadata"))?;
    Ok(result)
}

pub(super) async fn put(
    catalog: &Catalog,
    store: &Store,
    name: String,
    bytes: Vec<u8>,
) -> anyhow::Result<()> {
    put_with_mode(catalog, store, name, bytes, false).await
}

pub(super) async fn put_with_mode(
    catalog: &Catalog,
    store: &Store,
    name: String,
    bytes: Vec<u8>,
    create: bool,
) -> anyhow::Result<()> {
    let kind = kind(&name)?;
    let packs = refs(&bytes)?;
    let sha = Sha256::digest(&bytes).into();
    let gate = catalog.acquire().await?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        if create {
            use object_store::ObjectStoreExt;
            match tokio::runtime::Handle::current().block_on(store.inner.head(&store.key(&name))) {
                Ok(_) => {
                    return Err(object_store::Error::AlreadyExists {
                        path: "native immutable pin".into(),
                        source: Box::new(std::io::Error::other("pin already exists")),
                    }
                    .into());
                }
                Err(object_store::Error::NotFound { .. }) => {}
                Err(e) => return Err(e.into()),
            }
        }
        gate.stage_pin(&store, &name, &bytes, sha, kind, &packs)?;
        let stamp = LocalObjects::open(&store)?.publish(&gate, &name, &bytes.into(), sha)?;
        gate.pin_live(&name, sha, stamp.modified_ms()?)
    })
    .await?
}

#[cfg(test)]
mod tests;
