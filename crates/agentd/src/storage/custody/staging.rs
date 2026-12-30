//! Bounded metadata-only orphan progress. Live encoders own kernel leases;
//! durable retirement authority survives losing the final marker file.
use super::{catalog::Gate, objects::LocalObjects};
use crate::store::Store;
use std::fs::{OpenOptions, ReadDir};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

mod cleanup;

#[derive(Default)]
pub(super) struct Scan {
    root: Option<(u64, u64)>,
    entries: Option<ReadDir>,
    retirement_after: Option<String>,
    pub(super) scratch: super::scratch::Scan,
    #[cfg(test)]
    crash_after_unlink: bool,
    #[cfg(test)]
    crash_after_directory: bool,
}

#[derive(Default, Debug)]
pub(super) struct Reaped {
    pub examined: usize,
    pub active: usize,
    pub unknown: usize,
    pub removed: usize,
    pub metadata_finished: usize,
    /// Link bytes removed, not unique physical blocks: a selected archive
    /// may already have another hard link to this same staged inode.
    pub unlinked_logical_bytes: u64,
}

pub(super) enum Outcome {
    Active,
    Unknown,
    Finished { directory: bool, bytes: u64 },
    Absent,
}
impl Reaped {
    fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Active => self.active += 1,
            Outcome::Unknown => self.unknown += 1,
            Outcome::Finished { directory, bytes } => {
                self.removed += usize::from(directory);
                self.metadata_finished += 1;
                self.unlinked_logical_bytes += bytes;
            }
            Outcome::Absent => {}
        }
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    name.strip_prefix(".archive-stage-").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 96
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

impl Scan {
    pub(super) fn reap(
        &mut self,
        gate: &Gate,
        store: &Store,
        budget: usize,
    ) -> anyhow::Result<Reaped> {
        gate.require_store(store)?;
        anyhow::ensure!((1..=128).contains(&budget), "archive scan budget exceeded");
        let backend = store
            .local_archives
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("native backend absent"))?;
        let path = backend.path_to_filesystem(&store.key(""))?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let meta = root.metadata()?;
        let identity = (meta.dev(), meta.ino());
        anyhow::ensure!(
            self.root.is_none_or(|expected| expected == identity),
            "archive scan root changed"
        );
        self.root = Some(identity);
        let cleanup = cleanup::Cleanup {
            gate,
            store,
            objects: LocalObjects::open(store)?,
            root,
            path,
            device: identity.0,
        };
        let pending = gate.archive_retirements(self.retirement_after.as_deref(), budget)?;
        self.retirement_after = if pending.len() == budget {
            pending.last().map(|(name, _)| name.clone())
        } else {
            None
        };
        let mut result = Reaped::default();
        for (name, expected) in pending {
            result.examined += 1;
            result.add(cleanup.one(&name, Some(expected), self)?);
        }
        if self.entries.is_none() {
            self.entries = Some(std::fs::read_dir(&cleanup.path)?);
        }
        for _ in result.examined..budget {
            let next = self.entries.as_mut().and_then(Iterator::next);
            let Some(entry) = next else {
                self.entries = None;
                break;
            };
            let entry = entry?;
            result.examined += 1;
            let filename = entry.file_name();
            let Some(name) = filename.to_str().filter(|name| valid_name(name)) else {
                continue;
            };
            result.add(cleanup.one(name, None, self)?);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
