//! Preserve only an exact never-registered preparation, under the stopped
//! stock process lease and the native admission/backup gates. No deletion,
//! restart, stale-base adoption or implicit retry. The unchanged backup parent
//! covers the preservation; fresh migration excludes its non-shard directory.
use super::*;
use crate::storage::custody::legacy_source::StockQuiescence;
use std::{
    fs::OpenOptions,
    io::Read,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    dev: u64,
    ino: u64,
}
fn identity(path: &Path) -> anyhow::Result<Identity> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    let meta = file.metadata()?;
    let named = std::fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no argument or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        meta.is_dir()
            && meta.uid() == uid
            && meta.mode() & 0o022 == 0
            && !named.file_type().is_symlink()
            && (meta.dev(), meta.ino()) == (named.dev(), named.ino()),
        "preservation directory is not the owned native inode"
    );
    Ok(Identity {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}
fn found(path: &Path) -> anyhow::Result<Option<Identity>> {
    match identity(path) {
        Ok(id) => Ok(Some(id)),
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
fn private_dir(path: &Path) -> anyhow::Result<Identity> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => File::open(
            path.parent()
                .ok_or_else(|| anyhow::anyhow!("preservation parent absent"))?,
        )?
        .sync_all()?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    anyhow::ensure!(
        std::fs::symlink_metadata(path)?.mode() & 0o077 == 0,
        "preservation directory is not private"
    );
    identity(path)
}
fn absent(path: &Path) -> anyhow::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(false),
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    operation: uuid::Uuid,
    data: Identity,
    store: Identity,
    original: Identity,
    destination: Identity,
    target: Identity,
    seed: Option<Identity>,
}
fn read_record(path: &Path) -> anyhow::Result<Record> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    // SAFETY: geteuid has no argument or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        m.is_file() && m.uid() == uid && m.mode() & 0o077 == 0 && m.len() <= 4096,
        "preservation journal is not private and bounded"
    );
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(4097).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= 4096, "preservation journal exceeds bound");
    Ok(serde_json::from_slice(&bytes)?)
}
fn move_once(from: &Path, to: &Path, expected: Identity) -> anyhow::Result<()> {
    match (found(from)?, found(to)?) {
        (Some(id), None) if id == expected => {
            let source = File::open(
                from.parent()
                    .ok_or_else(|| anyhow::anyhow!("source parent absent"))?,
            )?;
            let target = File::open(
                to.parent()
                    .ok_or_else(|| anyhow::anyhow!("target parent absent"))?,
            )?;
            let a = std::ffi::CString::new(
                from.file_name()
                    .ok_or_else(|| anyhow::anyhow!("source name absent"))?
                    .as_encoded_bytes(),
            )?;
            let b = std::ffi::CString::new(
                to.file_name()
                    .ok_or_else(|| anyhow::anyhow!("target name absent"))?
                    .as_encoded_bytes(),
            )?;
            // SAFETY: held directory descriptors and canonical single-component
            // names. Atomically refuse replacement on both supported platforms.
            #[cfg(target_os = "linux")]
            let result = unsafe {
                libc::renameat2(
                    source.as_raw_fd(),
                    a.as_ptr(),
                    target.as_raw_fd(),
                    b.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            #[cfg(target_os = "macos")]
            let result = unsafe {
                libc::renameatx_np(
                    source.as_raw_fd(),
                    a.as_ptr(),
                    target.as_raw_fd(),
                    b.as_ptr(),
                    libc::RENAME_EXCL,
                )
            };
            if result != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            target.sync_all()?;
            source.sync_all()?;
        }
        (None, Some(id)) if id == expected => {}
        _ => anyhow::bail!("unknown preservation rename layout; retain every input"),
    }
    anyhow::ensure!(
        found(from)?.is_none() && found(to)? == Some(expected),
        "preservation readback differs"
    );
    Ok(())
}
impl NativePrimary {
    /// Explicit preservation, not a migration or authorization to write native
    /// state. Repeating it can finish only the same durable inode-bound moves.
    pub fn preserve_stock_preparation(data: &Path, operation: uuid::Uuid) -> anyhow::Result<()> {
        preserve(data, operation, false)
    }
}
fn preserve(data: &Path, operation: uuid::Uuid, interrupt: bool) -> anyhow::Result<()> {
    anyhow::ensure!(!operation.is_nil(), "preservation operation is invalid");
    let owner = StockQuiescence::acquire(data)?;
    let data = data.canonicalize()?;
    let store = data.join("store");
    for path in [
        store.join(".native-profile-v1.json"),
        store.join(".native-cache-handoff-v1.json"),
        data.join("agentd/node/native-node-v1.json"),
        data.join(format!("agentd/legacy-node-{operation}")),
    ] {
        anyhow::ensure!(
            absent(&path)?,
            "cache handoff or selected writer forbids preservation"
        );
    }
    let target = store.join(format!(".native-v2-{operation}"));
    let seed = data.join(format!("agentd/.native-node-{operation}"));
    let shards = store.join("shards");
    let store_id = identity(&store)?;
    anyhow::ensure!(
        identity(&data.join("agentd"))?.dev == store_id.dev,
        "cache crosses store volume"
    );
    anyhow::ensure!(
        identity(&shards)?.dev == store_id.dev,
        "preservation crosses store volume"
    );
    let parent = shards.join(".native-preparations");
    anyhow::ensure!(
        private_dir(&parent)?.dev == store_id.dev,
        "preservation crosses store volume"
    );
    let destination = parent.join(operation.to_string());
    let destination_id = private_dir(&destination)?;
    let journal = destination.join("preservation-v1.json");
    let record = if journal.try_exists()? {
        read_record(&journal)?
    } else {
        anyhow::ensure!(
            std::fs::read_dir(&destination)?.next().is_none(),
            "unknown preservation destination"
        );
        let record = Record {
            version: 1,
            operation,
            data: identity(&data)?,
            store: store_id,
            original: identity(&data.join("agentd/node"))?,
            destination: destination_id,
            target: identity(&target)?,
            seed: found(&seed)?,
        };
        validate_target(&target)?;
        validate_seed(&seed, record.seed)?;
        anyhow::ensure!(
            record.target.dev == store_id.dev
                && record.seed.is_none_or(|id| id.dev == store_id.dev),
            "preservation must remain on the same filesystem"
        );
        let mut staged = tempfile::Builder::new()
            .prefix(".preservation-stage-")
            .tempfile_in(&destination)?;
        serde_json::to_writer(staged.as_file_mut(), &record)?;
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(&journal)
            .map_err(|e| e.error)?
            .sync_all()?;
        File::open(&destination)?.sync_all()?;
        record
    };
    anyhow::ensure!(
        record.version == 1
            && record.operation == operation
            && record.data == identity(&data)?
            && record.store == store_id
            && record.original == identity(&data.join("agentd/node"))?
            && record.destination == destination_id,
        "preservation journal domain differs"
    );
    let saved = destination.join("target");
    let actual = match (found(&target)?, found(&saved)?) {
        (Some(id), None) if id == record.target => &target,
        (None, Some(id)) if id == record.target => &saved,
        _ => anyhow::bail!("unknown preparation identity; retain every input"),
    };
    let (lease, gate) = validate_target(actual)?;
    let saved_seed = destination.join("seed");
    if let Some(id) = record.seed {
        match (found(&seed)?, found(&saved_seed)?) {
            (Some(actual), None) if actual == id => validate_seed(&seed, Some(id))?,
            (None, Some(actual)) if actual == id => validate_seed(&saved_seed, Some(id))?,
            _ => anyhow::bail!("unknown seed identity; retain every input"),
        }
    } else {
        anyhow::ensure!(
            found(&seed)?.is_none() && found(&saved_seed)?.is_none(),
            "unrecorded native seed"
        );
    }
    owner.require_data(&data)?;
    move_once(&target, &saved, record.target)?;
    if interrupt {
        anyhow::bail!("interrupted after preserving native preparation");
    }
    if let Some(id) = record.seed {
        move_once(&seed, &saved_seed, id)?;
    }
    owner.require_data(&data)?;
    // Keep inode locks through both renames. These handles deliberately do not
    // check their old names after moving the still-pending inactive directory.
    drop(gate);
    drop(lease);
    Ok(())
}
fn validate_seed(path: &Path, expected: Option<Identity>) -> anyhow::Result<()> {
    anyhow::ensure!(found(path)? == expected, "native seed identity differs");
    if expected.is_some() {
        anyhow::ensure!(
            std::fs::read_dir(path)?.next().is_none(),
            "partially written native seed requires owned recovery"
        );
    }
    Ok(())
}
fn validate_target(path: &Path) -> anyhow::Result<(super::super::backup_guard::Lease, File)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join(".native-preparation-pending"))?;
    let m = file.metadata()?;
    // SAFETY: geteuid has no argument or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        m.is_file() && m.uid() == uid && m.mode() & 0o077 == 0 && m.len() == 20,
        "preparation marker invalid"
    );
    let mut bytes = Vec::new();
    file.take(21).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes == b"legacy-migration-v1\n",
        "preparation marker differs"
    );
    let raw = raw(path)?;
    let catalog = Catalog::open(&path.join(".custody"))?;
    catalog.require_store(&raw)?;
    catalog.require_profile(2)?;
    let lease = catalog
        .collection_lease()?
        .ok_or_else(|| anyhow::anyhow!("backup lease absent"))?;
    let gate = catalog.unstarted_preservation_gate()?;
    Ok((lease, gate))
}

#[cfg(test)]
mod tests;
