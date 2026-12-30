//! Opt-in local archived copies. Local Raft snapshots never change encoding.
//!
//! Verify an unpublished compressed file through Store's real reader, durably
//! publish its sidecar, then link that same verified inode into the archive.
//! Only a successful publication permits ordinary thinning. Remote/NFS and
//! all-writer transitions require separate qualification before activation.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use futures::TryStreamExt;
use object_store::{CopyMode, CopyOptions, ObjectStore, ObjectStoreExt, PutMode, PutOptions};
use sha2::Digest;
use tokio_util::sync::CancellationToken;

use crate::packs::PackId;
use crate::restore_points::{SnapshotCopy, snapshot_name};
use crate::store::Store;
mod verification;

/// Fully encoded and read back, but not selected or used for retention yet.
/// Keeping staging separate lets custody register complete roots before the
/// atomic publication without holding the writer gate during compression.
pub(crate) struct StagedArchive {
    staging: tempfile::TempDir,
    _lease: File,
    staged: SnapshotCopy,
    verified: verification::Verified,
    content: String,
}

pub(crate) const STAGING_LEASE: &str = "archive-lease-v1";
impl StagedArchive {
    #[cfg(test)]
    pub(crate) fn abandon_for_test(self) -> std::path::PathBuf {
        let Self { staging, .. } = self;
        staging.keep()
    }
    pub(crate) fn meta(&self) -> &crate::sm::Meta {
        &self.verified.meta
    }
    pub(crate) fn target(&self, store: &Store, shard: u32, id: &str) -> SnapshotCopy {
        let identity = format!("{id}-zstd1-{}", self.content);
        SnapshotCopy {
            key: store.key(&snapshot_name(
                shard,
                &identity,
                self.staged.inc,
                self.staged.index,
                self.staged.clock_ms,
            )),
            stored_ms: 0,
            ..self.staged.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArchiveEncoding {
    #[default]
    Plain,
    Zstd,
}

struct Cancelled<R> {
    input: R,
    token: CancellationToken,
    hash: sha2::Sha256,
}
impl<R: Read> Read for Cancelled<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.token.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "archive encoding cancelled",
            ));
        }
        let count = self.input.read(bytes)?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
}

impl Store {
    /// Explicit instance-scoped choice; there is no environment activation.
    /// Only Unix file stores qualify for this first writer increment.
    pub fn with_archive_encoding(mut self, encoding: ArchiveEncoding) -> anyhow::Result<Self> {
        anyhow::ensure!(
            encoding == ArchiveEncoding::Plain || (cfg!(unix) && self.local_archives.is_some()),
            "compressed archive writer currently supports local Unix file stores only"
        );
        self.archive_encoding = encoding;
        Ok(self)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn write_compressed_snapshot(
        &self,
        shard: u32,
        id: &str,
        inc: u64,
        index: u64,
        clock_ms: i64,
        source: &File,
        packs: &[PackId],
    ) -> anyhow::Result<()> {
        let prepared = self
            .stage_compressed_snapshot(inc, index, clock_ms, source)
            .await?;
        self.publish_compressed_snapshot(shard, id, packs, prepared)
            .await?;
        Ok(())
    }

    pub(crate) async fn stage_compressed_snapshot(
        &self,
        inc: u64,
        index: u64,
        clock_ms: i64,
        source: &File,
    ) -> anyhow::Result<StagedArchive> {
        let backend = self
            .local_archives
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("local archive backend unavailable"))?;
        let root = backend.path_to_filesystem(&self.key(""))?;
        let mut source = source.try_clone()?;
        let token = CancellationToken::new();
        let _cancel_on_drop = token.clone().drop_guard();
        let cancel = token.clone();
        let (staging, lease, content) =
            tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                let length = source.metadata()?.len();
                anyhow::ensure!(
                    length <= 16 << 30,
                    "compressed archive input exceeds reader limit"
                );
                source.seek(SeekFrom::Start(0))?;
                let mut builder = tempfile::Builder::new();
                builder.prefix(".archive-stage-");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    builder.permissions(std::fs::Permissions::from_mode(0o700));
                }
                let directory = builder.tempdir_in(&root)?;
                let mut options = std::fs::OpenOptions::new();
                options.create_new(true).read(true).write(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let lease = options.open(directory.path().join(STAGING_LEASE))?;
                lease.lock()?;
                // Publish the recognizable liveness marker durably before writing
                // any archive body. Old/unknown staging is never inferred dead.
                lease.sync_all()?;
                File::open(directory.path())?.sync_all()?;
                File::open(&root)?.sync_all()?;
                let file = options.open(directory.path().join("snapshot"))?;
                let mut input = Cancelled {
                    input: source,
                    token: cancel,
                    hash: sha2::Sha256::new(),
                };
                let paced = crate::storage::snapshot_file::Paced::new(file);
                let mut output = io::BufWriter::with_capacity(64 << 10, paced);
                crate::storage::archive_codec::encode(&mut input, &mut output, length)?;
                output.flush()?;
                let file = output
                    .into_inner()
                    .map_err(|error| error.into_error())?
                    .into_inner();
                file.sync_all()?;
                File::open(directory.path())?.sync_all()?;
                File::open(root)?.sync_all()?;
                Ok((directory, lease, hex::encode(input.hash.finalize())))
            })
            .await??;
        let leaf = staging
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow::anyhow!("invalid archive staging directory"))?;
        let staged = SnapshotCopy {
            inc,
            index,
            clock_ms,
            stored_ms: 0,
            key: self.key(&format!("{leaf}/snapshot")),
        };
        // A sealed readback, including JSON/protocol/transport EOF validation,
        // happens before any selectable archive or new retention decision.
        let verified = verification::verify(self, &staged).await?;
        // A different, internally valid snapshot is not evidence that the
        // frozen input was stored. Bind readback to the exact native bytes
        // consumed by the encoder, including metadata/header and body.
        anyhow::ensure!(
            hex::encode(verified.sha256) == content,
            "archive readback differs from frozen source"
        );
        anyhow::ensure!(!token.is_cancelled(), "archive encoding cancelled");

        Ok(StagedArchive {
            staging,
            _lease: lease,
            staged,
            verified,
            content,
        })
    }

    /// Publish only an already-verified staged archive. The ordinary writer
    /// uses this directly; guarded custody runs this final section on its owned
    /// worker after registering roots, before any thinning/floor advancement.
    pub(crate) async fn publish_compressed_snapshot(
        &self,
        shard: u32,
        id: &str,
        packs: &[PackId],
        prepared: StagedArchive,
    ) -> anyhow::Result<SnapshotCopy> {
        let copy = prepared.target(self, shard, id);
        let StagedArchive {
            staging,
            _lease,
            staged,
            verified,
            content: _,
        } = prepared;
        let backend = self
            .local_archives
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("local archive backend unavailable"))?;
        let key = copy.key.clone();
        let sidecar = self.pack_refs_key(shard, &key);
        let mut packs = packs.to_vec();
        packs.sort_unstable();
        packs.dedup();
        let expected = bytes::Bytes::from(serde_json::to_vec(&packs)?);
        crate::store::count_put(&sidecar);
        match backend
            .put_opts(
                &sidecar,
                expected.clone().into(),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(_) => {}
            Err(object_store::Error::AlreadyExists { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        let actual = backend.get(&sidecar).await?;
        anyhow::ensure!(
            actual.meta.size == expected.len() as u64,
            "archive sidecar length differs"
        );
        // Canonical new-writer sidecars have known bytes. LocalFileSystem
        // streams 8 KiB chunks; never collect an existing object's full body.
        let mut input = actual.into_stream();
        let mut offset = 0;
        while let Some(chunk) = input.try_next().await? {
            anyhow::ensure!(
                expected[offset..].starts_with(&chunk),
                "archive sidecar differs"
            );
            offset += chunk.len();
        }
        anyhow::ensure!(offset == expected.len(), "archive sidecar truncated");
        // LocalFileSystem's create-mode copy is an atomic hard link. Its fsync
        // mode makes the verified data and new parent entries durable. It never
        // overwrites an existing archive, including a legacy/plain writer's.
        crate::store::count_put(&key);
        match backend
            .copy_opts(
                &staged.key,
                &key,
                CopyOptions::new().with_mode(CopyMode::Create),
            )
            .await
        {
            Ok(()) => {}
            Err(object_store::Error::AlreadyExists { .. }) => {
                let existing = SnapshotCopy {
                    key: key.clone(),
                    ..staged.clone()
                };
                let actual = verification::verify(self, &existing).await?;
                anyhow::ensure!(
                    verified == actual,
                    "existing archive differs from frozen source"
                );
            }
            Err(error) => return Err(error.into()),
        }
        // TempDir also removes staging on normal failure/cancellation. Abrupt
        // process death may leave an unselected staging directory; it is never
        // a restore base or a permanent pack pin. No new cleanup/GC policy here.
        tokio::task::spawn_blocking(move || staging.close()).await??;
        let meta = backend.head(&key).await?;
        Ok(SnapshotCopy {
            stored_ms: meta.last_modified.timestamp_millis(),
            ..copy
        })
    }
}

#[cfg(test)]
mod tests;
