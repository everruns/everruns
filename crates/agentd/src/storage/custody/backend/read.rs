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
        if let Selection::Captured(capture) = &self.catalog {
            return capture.public_prefix(&name).map_err(failed);
        }
        let gate = self.writable()?.acquire().await.map_err(failed)?;
        tokio::task::spawn_blocking(move || gate.public_prefix(&name))
            .await
            .map_err(|_| refused())?
            .map_err(failed)
    }
    pub(super) async fn readable(&self, key: &Path) -> object_store::Result<bool> {
        let name = self.name(key)?;
        if let Selection::Captured(capture) = &self.catalog {
            return capture.readable(&name, self.captured_scope).map_err(failed);
        }
        let gate = self.writable()?.acquire().await.map_err(failed)?;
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
        if let Selection::Captured(capture) = &self.catalog {
            return named
                .into_iter()
                .filter_map(
                    |(name, meta)| match capture.readable(&name, self.captured_scope) {
                        Ok(true) => Some(Ok(meta)),
                        Ok(false) => None,
                        Err(error) => Some(Err(failed(error))),
                    },
                )
                .collect();
        }
        let gate = self.writable()?.acquire().await.map_err(failed)?;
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

impl Managed {
    pub(super) async fn verify_imported_header(&self, key: &Path) -> object_store::Result<()> {
        let name = self.name(key)?;
        let expected = match &self.catalog {
            Selection::Captured(capture) => (
                capture.legacy_header(&name).map_err(failed)?,
                capture.feed_archive_seal(&name).map_err(failed)?,
            ),
            Selection::Live(_) => {
                let gate = self.writable()?.acquire().await.map_err(failed)?;
                let name = name.clone();
                tokio::task::spawn_blocking(move || {
                    Ok::<_, anyhow::Error>((
                        gate.legacy_header(&name)?,
                        gate.feed_archive_seal(&name)?,
                    ))
                })
                .await
                .map_err(|_| refused())?
                .map_err(failed)?
            }
        };
        if let Some((bytes, sha)) = expected.1 {
            let raw = self.source.clone();
            let name = name.clone();
            tokio::task::spawn_blocking(move || {
                LocalObjects::open(&raw)?.verify_read_only(&name, bytes, sha)
            })
            .await
            .map_err(|_| refused())?
            .map_err(failed)?;
        }
        if let Some(expected) = expected.0 {
            let raw = self.source.clone();
            tokio::task::spawn_blocking(move || {
                use std::os::unix::fs::OpenOptionsExt;
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(raw.local_root()?.join(name))?;
                let found = super::super::migration_history_header::probe(&file, 16 << 30)?;
                anyhow::ensure!(
                    found.header_sha == expected,
                    "imported legacy archive header changed"
                );
                Ok::<_, anyhow::Error>(())
            })
            .await
            .map_err(|_| refused())?
            .map_err(failed)?;
        }
        Ok(())
    }
}
