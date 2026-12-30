//! Bound metadata work per gate acquisition. No source bodies are read to
//! decide visibility, and failed metadata validation never exposes raw roots.
use super::*;

impl Managed {
    pub(super) fn listing_prefix(&self, prefix: Option<&Path>) -> object_store::Result<Path> {
        // LocalFileSystem's trait root is the filesystem root, whereas Store
        // carries its own prefix. Never turn list(None) into a host-wide walk.
        let root = self.source.key("");
        let Some(prefix) = prefix else {
            return Ok(root);
        };
        if prefix == &root || prefix.prefix_match(&root).is_some() {
            Ok(prefix.clone())
        } else {
            Err(refused())
        }
    }
    pub(super) async fn public_prefix(&self, key: &Path) -> object_store::Result<bool> {
        let name = self.name(key)?;
        let gate = self.catalog.acquire().await.map_err(failed)?;
        tokio::task::spawn_blocking(move || gate.public_prefix(&name))
            .await
            .map_err(|_| refused())?
            .map_err(failed)
    }
    pub(super) async fn readable(&self, key: &Path) -> object_store::Result<bool> {
        let name = self.name(key)?;
        let gate = self.catalog.acquire().await.map_err(failed)?;
        tokio::task::spawn_blocking(move || gate.readable(&name))
            .await
            .map_err(|_| refused())?
            .map_err(failed)
    }

    pub(super) async fn visible(
        &self,
        batch: Vec<object_store::Result<ObjectMeta>>,
    ) -> object_store::Result<Vec<ObjectMeta>> {
        if batch.len() > 128 {
            return Err(refused());
        }
        let named: Vec<_> = batch
            .into_iter()
            .map(|meta| {
                let meta = meta?;
                Ok((self.name(&meta.location)?, meta))
            })
            .collect::<object_store::Result<_>>()?;
        let gate = self.catalog.acquire().await.map_err(failed)?;
        tokio::task::spawn_blocking(move || {
            let mut visible = Vec::with_capacity(named.len());
            for (name, meta) in named {
                if gate.readable(&name)? {
                    visible.push(meta);
                }
            }
            Ok::<_, anyhow::Error>(visible)
        })
        .await
        .map_err(|_| refused())?
        .map_err(failed)
    }
}
