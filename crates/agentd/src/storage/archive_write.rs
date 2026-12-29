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
        let backend = self
            .local_archives
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("local archive backend unavailable"))?;
        let root = backend.path_to_filesystem(&self.key(""))?;
        let mut source = source.try_clone()?;
        let token = CancellationToken::new();
        let _cancel_on_drop = token.clone().drop_guard();
        let cancel = token.clone();
        let (staging, content) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let length = source.metadata()?.len();
            anyhow::ensure!(
                length <= 16 << 30,
                "compressed archive input exceeds reader limit"
            );
            source.seek(SeekFrom::Start(0))?;
            let directory = tempfile::Builder::new()
                .prefix(".archive-stage-")
                .tempdir_in(&root)?;
            let file = File::create(directory.path().join("snapshot"))?;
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
            Ok((directory, hex::encode(input.hash.finalize())))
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
        let verified = self.stage_snapshot(&staged).await?;
        anyhow::ensure!(!token.is_cancelled(), "archive encoding cancelled");

        // Native stamps can repeat across restarts/writers while map encoding
        // order differs. Frozen retries share a key; different sealed bytes do
        // not contend for one mutable archive. Existing name parsing is unchanged.
        let identity = format!("{id}-zstd1-{content}");
        let key = self.key(&snapshot_name(shard, &identity, inc, index, clock_ms));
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
                    key,
                    ..staged.clone()
                };
                let actual = self.stage_snapshot(&existing).await?;
                tokio::task::spawn_blocking(move || compare(verified, actual)).await??;
            }
            Err(error) => return Err(error.into()),
        }
        // TempDir also removes staging on normal failure/cancellation. Abrupt
        // process death may leave an unselected staging directory; it is never
        // a restore base or a permanent pack pin. No new cleanup/GC policy here.
        tokio::task::spawn_blocking(move || staging.close()).await??;
        Ok(())
    }
}

fn compare(
    (left_meta, mut left): (crate::sm::Meta, File),
    (right_meta, mut right): (crate::sm::Meta, File),
) -> anyhow::Result<()> {
    anyhow::ensure!(left_meta == right_meta, "existing archive metadata differs");
    anyhow::ensure!(
        left.metadata()?.len() == right.metadata()?.len(),
        "existing archive body differs"
    );
    let mut a = [0; 64 << 10];
    let mut b = [0; 64 << 10];
    loop {
        let count = left.read(&mut a)?;
        if count == 0 {
            break;
        }
        right.read_exact(&mut b[..count])?;
        anyhow::ensure!(a[..count] == b[..count], "existing archive body differs");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
