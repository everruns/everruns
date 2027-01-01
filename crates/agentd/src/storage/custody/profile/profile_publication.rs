//! Crash-resumable replacement of one stock profile under its process lease.
//! The immutable journal preserves the exact previous bytes; no copied inode
//! is adopted as a live owner and no old selection is deleted for recovery.
use super::super::legacy_source::StockQuiescence;
use super::*;
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
};

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    owner: uuid::Uuid,
    previous: Vec<u8>,
    next: Vec<u8>,
}
pub(super) struct ProfileUpdate {
    data: PathBuf,
    journal: Journal,
    parent: (u64, u64),
}
pub(super) fn read(path: &Path, limit: u64) -> anyhow::Result<Vec<u8>> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let before = file.metadata()?;
    // SAFETY: geteuid has no argument or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        before.is_file()
            && before.uid() == uid
            && before.mode() & 0o077 == 0
            && before.len() <= limit,
        "stock recovery control is not private/owned/bounded"
    );
    let mut bytes = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    let named = std::fs::symlink_metadata(path)?;
    let stamp = |m: &std::fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    anyhow::ensure!(
        bytes.len() as u64 <= limit
            && stamp(&before) == stamp(&after)
            && stamp(&after) == stamp(&named)
            && !named.file_type().is_symlink(),
        "stock recovery control changed"
    );
    Ok(bytes)
}
impl ProfileUpdate {
    pub(super) fn prepare(
        data: &Path,
        lease: &StockQuiescence,
        owner: uuid::Uuid,
        next: Vec<u8>,
    ) -> anyhow::Result<Self> {
        lease.require_data(data)?;
        anyhow::ensure!(
            next.len() <= 4096 && !owner.is_nil(),
            "stock profile update exceeds bounds"
        );
        let path = data.join("store");
        let meta = std::fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "stock profile parent changed"
        );
        let parent = (meta.dev(), meta.ino());
        let target = path.join(".native-profile-v1.json");
        let log = path.join(format!(".native-profile-recovery-{owner}.json"));
        let journal = match read(&log, 40 << 10) {
            Ok(bytes) => {
                let journal: Journal = serde_json::from_slice(&bytes)?;
                anyhow::ensure!(
                    journal.version == 1
                        && journal.owner == owner
                        && journal.next == next
                        && journal.previous.len() <= 4096
                        && journal.next.len() <= 4096,
                    "stock profile recovery journal differs"
                );
                journal
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                let previous = read(&target, 4096)?;
                anyhow::ensure!(
                    previous != next,
                    "profile update lacks its durable recovery journal"
                );
                let journal = Journal {
                    version: 1,
                    owner,
                    previous,
                    next,
                };
                let mut pending = tempfile::Builder::new()
                    .prefix(".profile-recovery-stage-")
                    .tempfile_in(&path)?;
                serde_json::to_writer(pending.as_file_mut(), &journal)?;
                pending.as_file().sync_all()?;
                lease.require_data(data)?;
                pending
                    .persist_noclobber(&log)
                    .map_err(|e| e.error)?
                    .sync_all()?;
                File::open(&path)?.sync_all()?;
                journal
            }
            Err(error) => return Err(error),
        };
        let current = read(&target, 4096)?;
        anyhow::ensure!(
            current == journal.previous || current == journal.next,
            "stock profile was superseded; preserve every recovery record"
        );
        Ok(Self {
            data: data.to_owned(),
            journal,
            parent,
        })
    }
    pub(super) fn commit(&self, lease: &StockQuiescence, interrupt: bool) -> anyhow::Result<()> {
        lease.require_data(&self.data)?;
        let parent = self.data.join("store");
        let meta = std::fs::symlink_metadata(&parent)?;
        anyhow::ensure!(
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && (meta.dev(), meta.ino()) == self.parent,
            "stock profile ownership domain changed"
        );
        let log = parent.join(format!(
            ".native-profile-recovery-{}.json",
            self.journal.owner
        ));
        let persisted: Journal = serde_json::from_slice(&read(&log, 40 << 10)?)?;
        anyhow::ensure!(
            persisted == self.journal,
            "stock profile recovery journal changed"
        );
        let target = parent.join(".native-profile-v1.json");
        let current = read(&target, 4096)?;
        anyhow::ensure!(
            current == self.journal.previous || current == self.journal.next,
            "stock profile changed before publication"
        );
        if interrupt {
            anyhow::bail!("interrupted after durable stock profile intent");
        }
        if current != self.journal.next {
            let mut pending = tempfile::Builder::new()
                .prefix(".profile-selection-stage-")
                .tempfile_in(&parent)?;
            pending.write_all(&self.journal.next)?;
            pending.as_file().sync_all()?;
            lease.require_data(&self.data)?;
            // The stock process lease excludes cooperative profile publishers.
            // The journal preserves the exact prior selection before replacement.
            pending.persist(&target).map_err(|e| e.error)?.sync_all()?;
            File::open(&parent)?.sync_all()?;
        }
        anyhow::ensure!(
            read(&target, 4096)? == self.journal.next,
            "stock profile readback differs"
        );
        lease.require_data(&self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn setup() -> (tempfile::TempDir, StockQuiescence) {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join("store")).unwrap();
        std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
        let path = data.path().join("store/.native-profile-v1.json");
        std::fs::write(&path, b"original").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let owner = StockQuiescence::acquire(data.path()).unwrap();
        (data, owner)
    }
    #[test]
    fn interrupted_selection_resumes_exact_intent_and_keeps_previous_bytes() {
        let (data, lease) = setup();
        let owner = uuid::Uuid::new_v4();
        let update = ProfileUpdate::prepare(data.path(), &lease, owner, b"next".to_vec()).unwrap();
        assert!(update.commit(&lease, true).is_err());
        assert_eq!(
            read(&data.path().join("store/.native-profile-v1.json"), 4096).unwrap(),
            b"original"
        );
        drop(update);
        let update = ProfileUpdate::prepare(data.path(), &lease, owner, b"next".to_vec()).unwrap();
        update.commit(&lease, false).unwrap();
        update.commit(&lease, false).unwrap();
        let recovered =
            ProfileUpdate::prepare(data.path(), &lease, owner, b"next".to_vec()).unwrap();
        recovered.commit(&lease, false).unwrap();
        let journal: Journal = serde_json::from_slice(
            &read(
                &data
                    .path()
                    .join(format!("store/.native-profile-recovery-{owner}.json")),
                40 << 10,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(journal.previous, b"original");
        assert_eq!(journal.next, b"next");
    }
    #[test]
    fn different_intent_foreign_selection_and_changed_parent_are_refused() {
        let (data, lease) = setup();
        let owner = uuid::Uuid::new_v4();
        let update = ProfileUpdate::prepare(data.path(), &lease, owner, b"next".to_vec()).unwrap();
        assert!(ProfileUpdate::prepare(data.path(), &lease, owner, b"other".to_vec()).is_err());
        std::fs::write(
            data.path().join("store/.native-profile-v1.json"),
            b"foreign",
        )
        .unwrap();
        assert!(update.commit(&lease, false).is_err());
        std::fs::rename(
            data.path().join("store"),
            data.path().join("preserved-store"),
        )
        .unwrap();
        std::fs::create_dir(data.path().join("store")).unwrap();
        assert!(update.commit(&lease, false).is_err());
        assert_eq!(
            read(
                &data.path().join("preserved-store/.native-profile-v1.json"),
                4096
            )
            .unwrap(),
            b"foreign"
        );
    }
}
