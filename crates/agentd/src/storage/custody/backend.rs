//! Managed API boundary, private until all normal producer adapters qualify.
//! Opaque callers cannot publish/select an archive or WAL, delete collectible
//! data, or complete a multipart upload into a root-bearing namespace.
//! This wrapper does not fence old processes accessing the filesystem directly.
use super::{catalog::Catalog, objects::LocalObjects};
use crate::store::Store;
use futures::{StreamExt, stream::BoxStream};
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore,
    ObjectStoreExt, PutMode, PutMultipartOptions, PutOptions, PutPayload, PutResult, path::Path,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

mod read;

#[derive(Clone)]
enum Selection {
    Live(Box<Catalog>),
    Captured(Arc<super::backup_read::Captured>),
}
impl Managed {
    fn writable(&self) -> object_store::Result<&Catalog> {
        match &self.catalog {
            Selection::Live(catalog) => Ok(catalog),
            Selection::Captured(_) => Err(refused()),
        }
    }
}
pub(super) fn captured(store: &Store, selection: Arc<super::backup_read::Captured>) -> Store {
    captured_scope(store, selection, None)
}
pub(super) fn captured_scope(
    store: &Store,
    selection: Arc<super::backup_read::Captured>,
    scope: Option<[u8; 12]>,
) -> Store {
    let mut view = store.clone();
    view.inner = Arc::new(Managed {
        source: store.clone(),
        catalog: Selection::Captured(selection),
        captured_scope: scope,
    });
    view.local_archives = None;
    view.native_custody = true;
    view.native_profile = None;
    view
}

#[derive(Clone)]
struct Managed {
    source: Store,
    catalog: Selection,
    captured_scope: Option<[u8; 12]>,
}
impl std::fmt::Debug for Managed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native custody backend")
    }
}
impl std::fmt::Display for Managed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native custody backend")
    }
}

/// Construction alone is not activation. Keep this private while the ordinary
/// Node, shipper, restore and legacy/version transition adapters are completed.
pub(super) fn guarded(store: &Store, catalog: &Catalog) -> anyhow::Result<Store> {
    catalog.require_store(store)?;
    LocalObjects::open(store)?;
    let mut guarded = store.clone();
    guarded.inner = Arc::new(Managed {
        source: store.clone(),
        catalog: Selection::Live(Box::new(catalog.clone())),
        captured_scope: None,
    });
    // Ordinary compressed archive APIs use a separate native backend. Do not
    // leave that escape hatch on the managed handle: qualified source adapters
    // own their private raw Store and register custody before publication.
    guarded.local_archives = None;
    guarded.native_custody = true;
    Ok(guarded)
}

fn refused() -> object_store::Error {
    object_store::Error::NotSupported {
        source: Box::new(std::io::Error::other(
            "mutation requires a qualified source or collector adapter",
        )),
    }
}
fn failed(error: anyhow::Error) -> object_store::Error {
    match error.downcast::<object_store::Error>() {
        Ok(error) => error,
        Err(error) => object_store::Error::Generic {
            store: "native custody",
            source: Box::new(std::io::Error::other(error.to_string())),
        },
    }
}
fn export(name: &str) -> bool {
    name.starts_with("exports/")
}

enum Write {
    Pin,
    Data,
    Export,
    Metadata,
    Feed,
}
impl Managed {
    fn name(&self, key: &Path) -> object_store::Result<String> {
        super::relative(&self.source, key).map_err(|_| refused())
    }
    fn write(&self, key: &Path) -> object_store::Result<Write> {
        let name = self.name(key)?;
        let mut parts = name.split('/');
        let family = parts.next().ok_or_else(refused)?;
        match family {
            "packs-pinned" | "history-custody" | "feed-custody" => {
                super::pins::kind(&name).map_err(|_| refused())?;
                Ok(Write::Pin)
            }
            "packs" => {
                let fields: Vec<_> = parts.collect();
                let [shard, inc, leaf] = fields.as_slice() else {
                    return Err(refused());
                };
                let Some((writer, stamp)) =
                    leaf.strip_suffix(".pack").and_then(|s| s.split_once('-'))
                else {
                    return Err(refused());
                };
                let id = crate::packs::PackId {
                    shard: shard.parse().map_err(|_| refused())?,
                    inc: inc
                        .strip_prefix('i')
                        .ok_or_else(refused)?
                        .parse()
                        .map_err(|_| refused())?,
                    writer: writer.parse().map_err(|_| refused())?,
                    stamp: stamp.parse().map_err(|_| refused())?,
                };
                if self.source.pack_key(id) != *key {
                    return Err(refused());
                }
                Ok(Write::Data)
            }
            // These namespaces contain data, not a selectable snapshot/WAL or
            // pin. Do not expand collection to blobs/workspaces as a side effect.
            "blobs" | "orgs" | "sessions" | "file-lists" => Ok(Write::Data),
            "exports" => Ok(Write::Export),
            "event-custody" | "event-custody-index" => Ok(Write::Metadata),
            "feed" if super::feed_archive::valid_name(&name) => Ok(Write::Feed),
            // Indirect feed/index sources also need their typed adapter; an
            // arbitrary JSON body cannot assert a complete reference manifest.
            _ => Err(refused()),
        }
    }
}

#[async_trait::async_trait]
impl ObjectStore for Managed {
    async fn put_opts(
        &self,
        key: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<PutResult> {
        let catalog = self.writable()?;
        let kind = self.write(key)?;
        if matches!(kind, Write::Export) {
            // Generated exports are deliberately outside the immutable custody
            // roots (as with export multipart/delete). Preserve ordinary
            // overwrite/precondition semantics instead of leaking pack policy.
            return self.source.inner.put_opts(key, payload, opts).await;
        }
        if matches!(opts.mode, PutMode::Update(_))
            || !opts.attributes.is_empty()
            || !opts.tags.is_empty()
        {
            return Err(refused());
        }
        let name = self.name(key)?;
        if matches!(kind, Write::Feed) {
            if !matches!(opts.mode, PutMode::Overwrite)
                || payload.content_length() > super::feed_archive::MAX_BYTES
            {
                return Err(refused());
            }
            let bytes = payload
                .iter()
                .flat_map(|chunk| chunk.iter().copied())
                .collect();
            super::feed_archive::put(catalog, &self.source, name, bytes)
                .await
                .map_err(failed)?;
        } else if matches!(kind, Write::Metadata) {
            if !matches!(opts.mode, PutMode::Create)
                || payload.content_length() > crate::event_custody::MAX_MANIFEST_BYTES
            {
                return Err(refused());
            }
            let bytes = payload
                .iter()
                .flat_map(|chunk| chunk.iter().copied())
                .collect();
            if !super::metadata::put(catalog, &self.source, name, bytes)
                .await
                .map_err(failed)?
            {
                return Err(object_store::Error::AlreadyExists {
                    path: "native feed metadata".into(),
                    source: Box::new(std::io::Error::other("metadata already selected")),
                });
            }
        } else if matches!(kind, Write::Pin) {
            if payload.content_length() > super::pins::MAX_BYTES {
                return Err(refused());
            }
            // Pin metadata has an independent 4MiB bound; this never buffers a
            // snapshot, full WAL range or data upload to discover references.
            let bytes: Vec<u8> = payload
                .iter()
                .flat_map(|chunk| chunk.iter().copied())
                .collect();
            super::pins::put_with_mode(
                catalog,
                &self.source,
                name,
                bytes,
                matches!(opts.mode, PutMode::Create),
            )
            .await
            .map_err(failed)?;
        } else {
            let gate = catalog.acquire().await.map_err(failed)?;
            let source = self.source.clone();
            let create = matches!(opts.mode, PutMode::Create);
            tokio::task::spawn_blocking(move || {
                if create {
                    match tokio::runtime::Handle::current()
                        .block_on(source.inner.head(&source.key(&name)))
                    {
                        Ok(_) => {
                            return Err(object_store::Error::AlreadyExists {
                                path: "native immutable object".into(),
                                source: Box::new(std::io::Error::other("object already exists")),
                            });
                        }
                        Err(object_store::Error::NotFound { .. }) => {}
                        Err(e) => return Err(e),
                    }
                }
                let mut hash = Sha256::new();
                for bytes in payload.iter() {
                    hash.update(bytes);
                }
                LocalObjects::open(&source)
                    .and_then(|local| local.publish(&gate, &name, &payload, hash.finalize().into()))
                    .map_err(failed)?;
                Ok(())
            })
            .await
            .map_err(|_| refused())??;
        }
        Ok(PutResult {
            e_tag: None,
            version: None,
            extensions: Default::default(),
        })
    }
    async fn put_multipart_opts(
        &self,
        key: &Path,
        opts: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.writable()?;
        let name = self.name(key)?;
        // Generated exports are not collector roots or collectible history.
        // In particular, this cannot complete into packs, pins, WAL or bases.
        if !export(&name) {
            return Err(refused());
        }
        self.source.inner.put_multipart_opts(key, opts).await
    }
    async fn get_opts(&self, key: &Path, opts: GetOptions) -> object_store::Result<GetResult> {
        if !self.readable(key).await? {
            return Err(object_store::Error::NotFound {
                path: "unselected primary source".into(),
                source: Box::new(std::io::Error::other("source publication is not live")),
            });
        }
        self.verify_imported_header(key).await?;
        self.source.inner.get_opts(key, opts).await
    }
    fn delete_stream(
        &self,
        keys: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        if self.writable().is_err() {
            return Box::pin(keys.map(|_| Err(refused())));
        }
        let source = self.source.clone();
        Box::pin(keys.then(move |key| {
            let source = source.clone();
            async move {
                let key = key?;
                let name = super::relative(&source, &key).map_err(|_| refused())?;
                if !export(&name) {
                    return Err(refused());
                }
                source.inner.delete(&key).await?;
                Ok(key)
            }
        }))
    }
    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        let prefix = match self.listing_prefix(prefix) {
            Ok(prefix) => prefix,
            Err(error) => return Box::pin(futures::stream::once(async move { Err(error) })),
        };
        let managed = self.clone();
        Box::pin(
            self.source
                .inner
                .list(Some(&prefix))
                .chunks(128)
                .then(move |batch| {
                    let managed = managed.clone();
                    async move {
                        match managed.visible(batch).await {
                            Ok(items) => items.into_iter().map(Ok).collect::<Vec<_>>(),
                            Err(error) => vec![Err(error)],
                        }
                    }
                })
                .flat_map(futures::stream::iter),
        )
    }
    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
        let prefix = self.listing_prefix(prefix)?;
        let result = self.source.inner.list_with_delimiter(Some(&prefix)).await?;
        let mut objects = Vec::new();
        for batch in result.objects.chunks(128) {
            objects.extend(
                self.visible(batch.iter().cloned().map(Ok).collect())
                    .await?,
            );
        }
        let mut common_prefixes = Vec::new();
        for prefix in result.common_prefixes {
            // Folders are not shipment receipts. Keep ordinary traversal of
            // source namespaces; the objects themselves are filtered above.
            if self.public_prefix(&prefix).await? {
                common_prefixes.push(prefix);
            }
        }
        Ok(ListResult {
            objects,
            common_prefixes,
            extensions: result.extensions,
        })
    }
    async fn copy_opts(
        &self,
        from: &Path,
        to: &Path,
        opts: CopyOptions,
    ) -> object_store::Result<()> {
        self.writable()?;
        if !export(&self.name(from)?) || !export(&self.name(to)?) {
            return Err(refused());
        }
        self.source.inner.copy_opts(from, to, opts).await
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod transition_tests;
#[cfg(test)]
mod visibility_tests;
