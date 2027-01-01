//! Resume a selected initial transfer only. Missing control, changed source,
//! cache writes or a completed activation never authorize replaying preparation.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

struct Hashed<R> {
    input: R,
    hash: Sha256,
    bytes: u64,
}
impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.input.read(out)?;
        self.bytes = self
            .bytes
            .checked_add(n as u64)
            .filter(|n| *n <= (1 << 30) + (64 << 10))
            .ok_or_else(|| std::io::Error::other("initial migration image exceeds resume bound"))?;
        self.hash.update(&out[..n]);
        Ok(n)
    }
}

impl StagedLegacy {
    pub(in crate::storage::custody) async fn resume_seeded(
        source: LegacySource,
        uri: &str,
        data: &Path,
        operation: uuid::Uuid,
    ) -> anyhow::Result<SeededLegacy> {
        source.verify_archived_boundary().await?;
        let owner = source.clone_quiescence();
        owner.require_data(data)?;
        let journal = super::super::super::migration_journal::Journal::reopen(data, &owner)?;
        let (previous, cache) = journal.locations(&owner, operation)?;
        let old = std::fs::symlink_metadata(previous)?;
        anyhow::ensure!(
            (old.dev(), old.ino()) == source.cache_identity(),
            "preserved cache differs from source proof"
        );
        let (root, cadence, writer_version) = super::super::options(uri)?;
        anyhow::ensure!(writer_version == 2, "migration resume requires native-v2");
        let raw = super::super::raw(&root)?;
        let actual = std::fs::symlink_metadata(raw.local_root()?)?;
        let expected =
            std::fs::symlink_metadata(data.join(format!("store/.native-v2-{operation}")))?;
        anyhow::ensure!(
            expected.is_dir()
                && !expected.file_type().is_symlink()
                && (actual.dev(), actual.ino()) == (expected.dev(), expected.ino()),
            "migration resume target differs from operation"
        );
        let pending_path = root.join(".native-preparation-pending");
        let mut pending = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&pending_path)?;
        let marker = pending.metadata()?;
        // SAFETY: geteuid takes no pointers or caller preconditions.
        let uid = unsafe { libc::geteuid() };
        anyhow::ensure!(
            marker.is_file()
                && marker.uid() == uid
                && marker.mode() & 0o077 == 0
                && marker.len() <= 128,
            "migration pending marker is unqualified"
        );
        let mut body = Vec::new();
        (&mut pending).take(129).read_to_end(&mut body)?;
        anyhow::ensure!(
            body == b"legacy-migration-v1\n",
            "migration pending marker differs"
        );
        let catalog =
            Catalog::open(&root.join(".custody"))?.scoped(0, source.state().state.incarnation);
        let copy = catalog.legacy_seed_copy(&source, &raw).await?;
        let actor = catalog.actor(1).await?;
        let local = super::super::super::node::local(&cache, actor.token().local_identity())?;
        let cache_meta = std::fs::symlink_metadata(&cache)?;
        let cache_identity = (cache_meta.dev(), cache_meta.ino());
        journal.require_bindings(operation, source.cache_identity(), cache_identity)?;
        let path = cache.clone();
        let selected = copy.clone();
        let term = source.committed().leader_id.term;
        let keep_owner = owner.clone();
        let keep_actor = actor.clone();
        let keep_local = local.try_clone()?;
        let sha = tokio::task::spawn_blocking(move || {
            keep_owner.check()?;
            keep_actor.check_owned()?;
            let result =
                super::super::super::catalog::verify_unstarted_legacy_cache(&path, &selected, term);
            keep_owner.check()?;
            drop(keep_local);
            result
        })
        .await??;
        let log = source.committed();
        let membership = source.state().state.membership.clone();
        let incarnation = source.state().state.incarnation;
        let clock = source.state().state.clock_ms;
        let protocol = source.state().state.active_protocol_version;
        let keep_owner = owner.clone();
        let keep_actor = actor.clone();
        let keep_local = std::sync::Arc::new(local.try_clone()?);
        raw.with_archived_reader(&copy, move |input| {
            let local_lease = keep_local.clone();
            keep_owner.check()?;
            keep_actor.check_owned()?;
            #[derive(serde::Deserialize)]
            struct Boundary {
                last_applied: Option<crate::types::LogId>,
                #[serde(default)]
                incarnation: u64,
                #[serde(default)]
                clock_ms: i64,
                #[serde(default)]
                active_protocol_version: u32,
            }
            let mut input = Hashed {
                input,
                hash: Sha256::new(),
                bytes: 0,
            };
            let (meta, boundary): (_, Boundary) = crate::sm::project_archived_reader(
                std::io::BufReader::with_capacity(64 << 10, &mut input),
            )?;
            anyhow::ensure!(
                <[u8; 32]>::from(input.hash.finalize()) == sha
                    && meta.last_log_id == Some(log)
                    && meta.last_membership == membership
                    && boundary.last_applied == Some(log)
                    && boundary.incarnation == incarnation
                    && boundary.clock_ms == clock
                    && boundary.active_protocol_version == protocol,
                "resumed seed differs from verified stopped source"
            );
            keep_owner.check()?;
            keep_actor.check_owned()?;
            drop(local_lease);
            Ok(())
        })
        .await?;
        source.check()?;
        let source = source.into_proof();
        Ok(SeededLegacy {
            stage: Self {
                source,
                primary: NativePrimary {
                    raw,
                    catalog,
                    cadence,
                    writer_version,
                },
                copy,
                pending,
                pending_path,
            },
            local,
            actor,
            cache_identity,
        })
    }
}
