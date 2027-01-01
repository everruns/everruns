//! Stock profile publication follows the owned cache swap and precedes removal
//! of the preparation marker. Readers refuse either incomplete side of a crash.
//! The explicit CLI requires source exclusion, durable resume and witnessed
//! historical routing before this publication can select the native writer.
use super::*;
use std::{fs::OpenOptions, io::Read};

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cache {
    dev: u64,
    ino: u64,
}
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: u8,
    operation: uuid::Uuid,
    store_uri: String,
    logical_store: String,
    cache: Cache,
}
fn directory(path: &Path, expected: (u64, u64)) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        meta.is_dir() && !meta.file_type().is_symlink() && (meta.dev(), meta.ino()) == expected,
        "stock profile directory differs from owned preparation"
    );
    Ok(())
}
fn selected(path: &Path) -> anyhow::Result<Option<Selection>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    // SAFETY: geteuid takes no arguments or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        meta.is_file() && meta.uid() == uid && meta.mode() & 0o077 == 0 && meta.len() <= 4096,
        "stock profile record is not private and bounded"
    );
    let mut bytes = Vec::new();
    (&file).take(4097).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= 4096, "stock profile record exceeds bound");
    let record = serde_json::from_slice(&bytes)?;
    let named = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        named.is_file()
            && (
                named.dev(),
                named.ino(),
                named.len(),
                named.mtime(),
                named.mtime_nsec()
            ) == (
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec()
            ),
        "stock profile record changed"
    );
    Ok(Some(record))
}
impl SeededLegacy {
    pub(in crate::storage::custody) fn publish_stock(
        &self,
        data: &Path,
        operation: uuid::Uuid,
        store_uri: &str,
    ) -> anyhow::Result<()> {
        let owner = self.stage.source.clone_quiescence();
        owner.require_data(data)?;
        self.actor.check_owned()?;
        self.stage
            .primary
            .catalog
            .require_legacy_reservations(&self.stage.source)?;
        anyhow::ensure!(
            store_uri.len() <= 512
                && !store_uri.contains('%')
                && store_uri.starts_with("native-v2+file:///data/store/"),
            "stock native URI is not supported"
        );
        let (container, cadence, version) = super::super::options(store_uri)?;
        let name = format!(".native-v2-{operation}");
        anyhow::ensure!(
            version == 2
                && container == Path::new("/data/store").join(&name)
                && cadence == self.stage.primary.cadence,
            "stock native selection differs from verified preparation"
        );
        let parsed = url::Url::parse(store_uri.trim_start_matches("native-v2+"))?;
        for (_, value) in parsed.query_pairs() {
            anyhow::ensure!(
                value.parse::<u64>()?.to_string() == value,
                "stock native interval is not canonical"
            );
        }
        let raw = self.stage.primary.raw.local_root()?;
        let root_meta = std::fs::symlink_metadata(raw)?;
        directory(
            &data.join("store").join(name),
            (root_meta.dev(), root_meta.ino()),
        )?;
        directory(&data.join("agentd/node"), self.cache_identity)?;
        directory(
            &data.join(format!("agentd/legacy-node-{operation}")),
            self.stage.source.cache_identity(),
        )?;
        anyhow::ensure!(
            !data
                .join(format!("agentd/.native-node-{operation}"))
                .try_exists()?,
            "stock cache handoff is not complete"
        );
        let journal = super::super::super::migration_journal::Journal::reopen(data, &owner)?;
        journal.require_bindings(
            operation,
            self.stage.source.cache_identity(),
            self.cache_identity,
        )?;
        self.stage.primary.catalog.require_profile(2)?;
        let record = Selection {
            version: 1,
            operation,
            store_uri: store_uri.to_owned(),
            logical_store: hex::encode(self.actor.token().local_identity().0),
            cache: Cache {
                dev: self.cache_identity.0,
                ino: self.cache_identity.1,
            },
        };
        let parent = data.join("store");
        let target = parent.join(".native-profile-v1.json");
        if let Some(existing) = selected(&target)? {
            anyhow::ensure!(
                existing == record,
                "stock profile already selects another preparation"
            );
            return Ok(());
        }
        // Small control metadata only. Persist without replacing any prior
        // selection; failure drops only this call's uniquely owned temporary.
        let mut pending = tempfile::Builder::new()
            .prefix(".native-profile-stage-")
            .tempfile_in(&parent)?;
        serde_json::to_writer(pending.as_file_mut(), &record)?;
        pending.as_file().sync_all()?;
        owner.require_data(data)?;
        pending
            .persist_noclobber(&target)
            .map_err(|error| error.error)?
            .sync_all()?;
        File::open(&parent)?.sync_all()?;
        anyhow::ensure!(
            selected(&target)? == Some(record),
            "stock profile publication readback differs"
        );
        owner.require_data(data)?;
        self.actor.check_owned()?;
        Ok(())
    }

    pub(in crate::storage::custody) fn finish_stock(
        self,
        data: &Path,
        operation: uuid::Uuid,
        store_uri: &str,
    ) -> anyhow::Result<NativePrimary> {
        self.publish_stock(data, operation, store_uri)?;
        self.finish(&data.join("agentd/node"))
    }
}
