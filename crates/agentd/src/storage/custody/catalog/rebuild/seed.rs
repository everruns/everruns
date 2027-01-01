//! Fresh-cache seed protocol. Owned markers precede all snapshot/WAL writes;
//! retry verifies durable bytes and never overwrites an unknown current image.
use super::*;
use openraft::storage::RaftLogStorage;
use sha2::{Digest, Sha256};
mod verification;
use std::{
    fs::OpenOptions,
    io::{BufRead, Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub(in crate::storage::custody) use verification::verify_unstarted_rebuild_cache;

pub(in crate::storage::custody) struct SeededRebuild {
    pub(super) prepared: PreparedRebuild,
    pub(super) caches: Vec<Cache>,
}
pub(super) struct Cache {
    pub(super) node: u64,
    pub(super) path: PathBuf,
    pub(super) identity: (u64, u64),
    _lock: File,
}
impl SeededRebuild {
    pub(in crate::storage::custody) fn seeded_nodes(&self) -> usize {
        self.caches.len()
    }
    pub(in crate::storage::custody) async fn preview(
        &self,
    ) -> anyhow::Result<crate::restore::Restored> {
        self.prepared.preview().await
    }
}
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u8,
    owner: Uuid,
    node: u64,
    source: String,
    sha: [u8; 32],
    body_bytes: u64,
    vote_term: u64,
}
struct Image {
    meta: crate::sm::Meta,
    body: File,
    full_bytes: u64,
    _scratch: super::super::super::Scratch,
}
struct Hashed<R> {
    input: R,
    hash: Sha256,
    bytes: u64,
    limit: u64,
}
impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let count = self.input.read(out)?;
        self.bytes = self
            .bytes
            .checked_add(count as u64)
            .filter(|n| *n <= self.limit)
            .ok_or_else(|| std::io::Error::other("seed source exceeds captured byte bound"))?;
        self.hash.update(&out[..count]);
        Ok(count)
    }
}

impl PreparedRebuild {
    pub(in crate::storage::custody) async fn seed(
        self,
        local: &BTreeMap<u64, PathBuf>,
    ) -> anyhow::Result<SeededRebuild> {
        self.seed_using(local, false).await
    }
    #[cfg(test)]
    pub(in crate::storage::custody) async fn seed_interrupted_after_snapshot(
        self,
        local: &BTreeMap<u64, PathBuf>,
    ) -> anyhow::Result<SeededRebuild> {
        self.seed_using(local, true).await
    }
    async fn seed_using(
        self,
        local: &BTreeMap<u64, PathBuf>,
        interrupt: bool,
    ) -> anyhow::Result<SeededRebuild> {
        anyhow::ensure!(
            local.keys().eq(self.plan.members.keys())
                && local.values().all(|path| path.is_absolute()),
            "native handoff requires every target member at a fresh absolute local cache"
        );
        let sha = content_sha(&self.copy)?;
        anyhow::ensure!(
            self.plan.log.leader_id.term.checked_add(2).is_some(),
            "native rebuild election term exhausted"
        );
        let target = self.target.clone();
        let raw = self.raw.clone();
        let copy = self.copy.clone();
        let plan = self.plan.clone();
        let local = local.clone();
        let (caches, body_bytes) = tokio::task::spawn_blocking(move || {
            let gate = target.gate()?;
            gate.verify_rebuild(&plan)?;
            let expected = gate.recovery_base(&raw, &copy)?;
            let (id, epoch, scope) = gate.frame_identity()?;
            let native = gate.anchors.fingerprint();
            let root = File::open(raw.local_root()?)?;
            gate.require_root_file(&root)?;
            let mut minimum = super::super::super::filesystem::free_bytes(&root)?;
            for path in local.values() {
                let file = File::open(path)?;
                super::super::super::filesystem::require_native(&file)?;
                minimum = minimum.min(super::super::super::filesystem::free_bytes(&file)?);
            }
            let needed = expected
                .bytes
                .checked_add(1 << 20)
                .and_then(|n| n.checked_mul(local.len() as u64))
                .and_then(|n| n.checked_add(expected.bytes))
                .and_then(|n| n.checked_add(1 << 30))
                .ok_or_else(|| anyhow::anyhow!("native seed capacity bound overflow"))?;
            // Conservative even for volumes sharing an underlying free pool.
            anyhow::ensure!(
                minimum >= needed,
                "native seed capacity below conservative aggregate preflight"
            );
            drop(gate);
            let source = super::super::super::relative(&raw, &copy.key)?;
            let mut caches = Vec::new();
            for (node, path) in local {
                let lock =
                    super::super::super::node::local(&path, (id, epoch, native, scope, node))?;
                let meta = std::fs::symlink_metadata(&path)?;
                let marker = Marker {
                    version: 1,
                    owner: plan.owner,
                    node,
                    source: source.clone(),
                    sha,
                    body_bytes: expected.bytes,
                    vote_term: plan.log.leader_id.term + 1,
                };
                seed_marker(&path, &marker)?;
                check_layout(
                    &path,
                    expected
                        .bytes
                        .checked_add(64 << 10)
                        .ok_or_else(|| anyhow::anyhow!("seed layout byte bound overflow"))?,
                )?;
                caches.push(Cache {
                    node,
                    path,
                    identity: (meta.dev(), meta.ino()),
                    _lock: lock,
                });
            }
            drop(target); // Actual control-file worker retained recovery lease.
            Ok::<_, anyhow::Error>((caches, expected.bytes))
        })
        .await??;
        let owner = self.target.clone();
        let image = self
            .raw
            .with_archived_reader(&self.copy, move |input| {
                let held = owner.clone();
                let gate = held.gate()?;
                let scratch = super::super::super::Scratch::new(&gate)?;
                drop(gate);
                let mut input = Hashed {
                    input,
                    hash: Sha256::new(),
                    bytes: 0,
                    limit: body_bytes
                        .checked_add(64 << 10)
                        .ok_or_else(|| anyhow::anyhow!("seed byte bound overflow"))?,
                };
                let (meta, body) = crate::sm::stage_archived_reader_to(
                    std::io::BufReader::with_capacity(64 << 10, &mut input),
                    scratch.file().try_clone()?,
                )?;
                anyhow::ensure!(
                    <[u8; 32]>::from(input.hash.finalize()) == sha
                        && body.metadata()?.len() == body_bytes,
                    "seed bytes differ from verified target source"
                );
                let full_bytes = input.bytes;
                drop(held);
                Ok(Image {
                    meta,
                    body,
                    full_bytes,
                    _scratch: scratch,
                })
            })
            .await?;
        anyhow::ensure!(
            image.meta.last_log_id == Some(self.plan.log)
                && image.meta.snapshot_id == self.plan.owner.to_string()
                && image.meta.last_membership == self.plan.membership(),
            "seed metadata differs from rebuild intent"
        );
        let owner = self.target.clone();
        let plan = self.plan.clone();
        let caches = tokio::task::spawn_blocking(move || {
            let mut image = image;
            let runtime = tokio::runtime::Handle::current();
            for (index, cache) in caches.iter().enumerate() {
                check_cache(cache)?;
                check_layout(&cache.path, image.full_bytes)?;
                let snapshots = cache.path.join("snapshots");
                let current = snapshots.join("current.snap");
                if std::fs::symlink_metadata(&current).is_ok() {
                    verify_snapshot(&current, image.full_bytes, sha)?;
                } else {
                    check_owned_tmp(&snapshots, &image.meta, image.full_bytes, false)?;
                    crate::sm::write_snapshot_stream(&snapshots, &image.meta, &mut image.body)?;
                    verify_snapshot(&current, image.full_bytes, sha)?;
                }
                check_owned_tmp(&snapshots, &image.meta, image.full_bytes, true)?;
                if interrupt && index == 0 {
                    anyhow::bail!("interrupted native seed after durable snapshot");
                }
                let wal_path = cache.path.join("wal");
                check_wal(&wal_path)?;
                let mut wal = crate::wal::Wal::open(wal_path)?;
                let vote = crate::types::Vote::new(plan.log.leader_id.term + 1, cache.node);
                runtime.block_on(async {
                    let state = wal.get_log_state().await?;
                    anyhow::ensure!(
                        state.last_log_id.is_none()
                            && state.last_purged_log_id.is_none()
                            && wal.read_committed().await?.is_none(),
                        "seed cache unexpectedly holds WAL history"
                    );
                    match wal.read_vote().await? {
                        Some(saved) => anyhow::ensure!(saved == vote, "seed cache vote differs"),
                        None => wal.save_vote(&vote).await?,
                    }
                    Ok::<_, anyhow::Error>(())
                })?;
                File::open(&cache.path)?.sync_all()?;
                check_cache(cache)?;
            }
            drop(owner); // Covers real fsync and nested owned WAL I/O.
            Ok::<_, anyhow::Error>(caches)
        })
        .await??;
        Ok(SeededRebuild {
            prepared: self,
            caches,
        })
    }
}

fn content_sha(copy: &SnapshotCopy) -> anyhow::Result<[u8; 32]> {
    let name = copy
        .key
        .filename()
        .and_then(|name| name.strip_suffix(".snap"))
        .ok_or_else(|| anyhow::anyhow!("native seed source name invalid"))?;
    let (_, hash) = name
        .rsplit_once("_zstd1_")
        .ok_or_else(|| anyhow::anyhow!("native seed source encoding invalid"))?;
    hex::decode(hash)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("native seed source digest invalid"))
}

pub(in crate::storage::custody) fn verify_unstarted_legacy_cache(
    path: &Path,
    copy: &SnapshotCopy,
    term: u64,
) -> anyhow::Result<[u8; 32]> {
    check_layout(path, (1 << 30) + (64 << 10))?;
    for name in [
        "native-rebuild-seed-v1.json",
        "native-rebuild-seed-v1.json.tmp",
        "snapshots/current.snap.tmp",
        "wal/meta.json.tmp",
    ] {
        anyhow::ensure!(
            !path.join(name).try_exists()?,
            "unresolved native seed control must be preserved"
        );
    }
    let snapshot = path.join("snapshots/current.snap");
    let bytes = std::fs::symlink_metadata(&snapshot)?.len();
    let expected = content_sha(copy)?;
    verify_snapshot(&snapshot, bytes, expected)?;
    let term = term
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("legacy seed term exhausted"))?;
    unstarted_wal(path, crate::types::Vote::new(term, 1))?;
    Ok(expected)
}
fn unstarted_wal(path: &Path, vote: crate::types::Vote) -> anyhow::Result<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fresh {
        purged: Option<crate::types::LogId>,
        vote: Option<crate::types::Vote>,
        committed: Option<crate::types::LogId>,
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join("wal/meta.json"))?;
    let mut body = Vec::new();
    file.take(4097).read_to_end(&mut body)?;
    anyhow::ensure!(body.len() <= 4096, "seed WAL control exceeds bound");
    let fresh: Fresh = serde_json::from_slice(&body)?;
    anyhow::ensure!(
        fresh.purged.is_none() && fresh.committed.is_none() && fresh.vote == Some(vote),
        "native seed has already participated; use ordinary recovery"
    );
    Ok(())
}
pub(super) fn check_cache(cache: &Cache) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(&cache.path)?;
    anyhow::ensure!(
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && (meta.dev(), meta.ino()) == cache.identity,
        "native seed directory replaced"
    );
    Ok(())
}
fn regular(path: &Path, limit: u64) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    // Snapshot/WAL writers keep their existing permission behavior. They are
    // contained by the separately qualified private (0700) cache directory.
    anyhow::ensure!(
        meta.is_file() && meta.len() <= limit,
        "unqualified native seed file"
    );
    Ok(())
}
fn seed_marker(path: &Path, expected: &Marker) -> anyhow::Result<()> {
    let name = path.join("native-rebuild-seed-v1.json");
    if std::fs::symlink_metadata(&name).is_ok() {
        regular(&name, 4096)?;
        anyhow::ensure!(
            std::fs::symlink_metadata(&name)?.mode() & 0o077 == 0,
            "native seed control must be private"
        );
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&name)?;
        let mut bytes = Vec::new();
        (&mut file).take(4097).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() <= 4096 && serde_json::from_slice::<Marker>(&bytes)? == *expected,
            "native seed belongs to another recovery/source"
        );
    } else {
        anyhow::ensure!(
            !path.join("wal").exists() && !path.join("snapshots").exists(),
            "unowned seed data must be preserved"
        );
        let tmp = path.join("native-rebuild-seed-v1.json.tmp");
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        if std::fs::symlink_metadata(&tmp).is_ok() {
            regular(&tmp, 4096)?;
            anyhow::ensure!(
                std::fs::symlink_metadata(&tmp)?.mode() & 0o077 == 0,
                "native seed temporary control must be private"
            );
        } else {
            options.create_new(true);
        }
        let mut file = options.open(&tmp)?;
        file.set_len(0)?;
        file.write_all(&serde_json::to_vec(expected)?)?;
        file.sync_all()?;
        std::fs::hard_link(&tmp, &name)?;
        std::fs::remove_file(tmp)?;
        File::open(path)?.sync_all()?;
    }
    Ok(())
}
fn check_layout(path: &Path, limit: u64) -> anyhow::Result<()> {
    for (index, entry) in std::fs::read_dir(path)?.enumerate() {
        anyhow::ensure!(index < 8, "native seed directory inventory exceeds bound");
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("unknown native seed entry"))?;
        anyhow::ensure!(
            matches!(
                name,
                "native-node-v1.json"
                    | "native-node-v1.lock"
                    | "native-rebuild-seed-v1.json"
                    | "native-rebuild-seed-v1.json.tmp"
                    | "snapshots"
                    | "wal"
            ),
            "unknown native seed entry must be preserved"
        );
        if matches!(name, "snapshots" | "wal") {
            let meta = std::fs::symlink_metadata(entry.path())?;
            anyhow::ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "native seed subdirectory unqualified"
            );
        }
    }
    let snapshots = path.join("snapshots");
    if snapshots.exists() {
        for (index, entry) in std::fs::read_dir(snapshots)?.enumerate() {
            anyhow::ensure!(index < 2, "native seed snapshot inventory exceeds bound");
            let entry = entry?;
            anyhow::ensure!(
                matches!(
                    entry.file_name().to_str(),
                    Some("current.snap" | "current.snap.tmp")
                ),
                "unknown snapshot must be preserved"
            );
            regular(&entry.path(), limit)?;
        }
    }
    check_wal(&path.join("wal"))
}
fn check_wal(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    for (index, entry) in std::fs::read_dir(path)?.enumerate() {
        anyhow::ensure!(index < 3, "native seed WAL inventory exceeds bound");
        let entry = entry?;
        let limit = match entry.file_name().to_str() {
            Some("00000000000000000000.seg") => 0,
            Some("meta.json" | "meta.json.tmp") => 4096,
            _ => anyhow::bail!("unknown or nonempty seed WAL must be preserved"),
        };
        regular(&entry.path(), limit)?;
    }
    Ok(())
}
fn verify_snapshot(path: &Path, len: u64, sha: [u8; 32]) -> anyhow::Result<()> {
    regular(path, len)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    anyhow::ensure!(
        file.metadata()?.len() == len,
        "existing seed snapshot length differs"
    );
    let mut hash = Sha256::new();
    let mut left = len;
    let mut buffer = [0; 64 << 10];
    while left > 0 {
        let n = buffer.len().min(usize::try_from(left)?);
        file.read_exact(&mut buffer[..n])?;
        hash.update(&buffer[..n]);
        left -= n as u64;
    }
    anyhow::ensure!(
        <[u8; 32]>::from(hash.finalize()) == sha,
        "existing seed snapshot differs; preserve it"
    );
    file.seek(SeekFrom::Start(0))?;
    Ok(())
}

fn check_owned_tmp(
    directory: &Path,
    meta: &crate::sm::Meta,
    limit: u64,
    replacement: bool,
) -> anyhow::Result<()> {
    let path = directory.join("current.snap.tmp");
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    regular(&path, limit)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let stamp = file.metadata()?;
    let mut header = Vec::new();
    std::io::BufReader::new(file)
        .take(64 << 10)
        .read_until(b'\n', &mut header)?;
    #[derive(serde::Deserialize)]
    struct Version {
        agentd_snapshot_format: u8,
        agentd_snapshot_protocol: u32,
    }
    let version: Version = serde_json::from_slice(&header)?;
    let actual: crate::sm::Meta = serde_json::from_slice(&header)?;
    anyhow::ensure!(
        header.last() == Some(&b'\n')
            && version.agentd_snapshot_format == 2
            && version.agentd_snapshot_protocol == 1
            && actual == *meta,
        "unqualified partial snapshot must be preserved"
    );
    if replacement {
        // Only an owned partial after an independently verified durable
        // current image. Never clear the sole current/rollback snapshot.
        let named = std::fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            (named.dev(), named.ino(), named.len()) == (stamp.dev(), stamp.ino(), stamp.len()),
            "seed temporary changed"
        );
        std::fs::remove_file(path)?;
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}
