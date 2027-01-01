//! A failed legacy rebuild may reserve a generation without ever writing state.
//! Preserve that compact upper bound, not only the active snapshot incarnation.
use super::*;

#[derive(PartialEq, Eq)]
struct Stamp(u64, u64, i64, i64, i64, i64);
fn stamp(meta: &std::fs::Metadata) -> Stamp {
    Stamp(
        meta.dev(),
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}
pub(super) struct Reservations {
    root: PathBuf,
    directory: Option<Stamp>,
    pub(super) floor: u64,
}
impl Reservations {
    fn directory(root: &Path) -> anyhow::Result<Option<std::fs::Metadata>> {
        let device = std::fs::symlink_metadata(root)?.dev();
        let mut path = root.to_path_buf();
        for name in ["shards", "0", "incarnations"] {
            path.push(name);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            anyhow::ensure!(
                meta.is_dir() && !meta.file_type().is_symlink() && meta.dev() == device,
                "legacy reservation directory is not on the owned native volume"
            );
        }
        Ok(Some(std::fs::symlink_metadata(path)?))
    }
    pub(super) fn inspect(root: &Path, active: u64) -> anyhow::Result<Self> {
        let before = Self::directory(root)?;
        let mut floor = active;
        if let Some(directory) = &before {
            for (index, entry) in std::fs::read_dir(root.join("shards/0/incarnations"))?.enumerate()
            {
                anyhow::ensure!(
                    index < 2048,
                    "legacy reservation count exceeds migration budget"
                );
                let entry = entry?;
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("legacy reservation name is invalid"))?;
                let value: u64 = name
                    .parse()
                    .map_err(|_| anyhow::anyhow!("legacy reservation is not canonical"))?;
                anyhow::ensure!(
                    value.to_string() == name,
                    "legacy reservation is not canonical"
                );
                let meta = std::fs::symlink_metadata(entry.path())?;
                anyhow::ensure!(
                    meta.is_file()
                        && !meta.file_type().is_symlink()
                        && meta.len() <= 64
                        && meta.dev() == directory.dev(),
                    "legacy reservation is not bounded control metadata"
                );
                floor = floor.max(value);
            }
        }
        anyhow::ensure!(
            floor < i64::MAX as u64,
            "legacy reservation exhausts native recovery generation space"
        );
        let value = Self {
            root: root.to_path_buf(),
            directory: before.as_ref().map(stamp),
            floor,
        };
        value.check()?;
        Ok(value)
    }
    pub(super) fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            Self::directory(&self.root)?.as_ref().map(stamp) == self.directory,
            "legacy reservations changed during migration; requalify source"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("shards/0/incarnations")).unwrap();
        root
    }

    #[test]
    fn reservation_floor_includes_active_and_every_canonical_claim() {
        let root = root();
        let dir = root.path().join("shards/0/incarnations");
        for claim in [0, 2, 23, 7] {
            std::fs::write(dir.join(claim.to_string()), b"1234567890123").unwrap();
        }
        assert_eq!(Reservations::inspect(root.path(), 4).unwrap().floor, 23);
        assert_eq!(Reservations::inspect(root.path(), 29).unwrap().floor, 29);
    }

    #[test]
    fn held_reservation_witness_rejects_a_new_claim_and_directory_replacement() {
        let root = root();
        let dir = root.path().join("shards/0/incarnations");
        let held = Reservations::inspect(root.path(), 4).unwrap();
        std::fs::write(dir.join("24"), b"123").unwrap();
        assert!(held.check().is_err());
        let held = Reservations::inspect(root.path(), 4).unwrap();
        std::fs::rename(&dir, root.path().join("previous")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert!(held.check().is_err());
    }

    #[test]
    fn absent_reservations_are_witnessed_and_cannot_appear_later() {
        let root = tempfile::tempdir().unwrap();
        let held = Reservations::inspect(root.path(), 9).unwrap();
        assert_eq!(held.floor, 9);
        std::fs::create_dir_all(root.path().join("shards/0/incarnations")).unwrap();
        assert!(held.check().is_err());
    }

    #[test]
    fn malformed_or_unbounded_reservations_fail_closed() {
        for name in ["01", "-1", "not-a-generation", "9223372036854775807"] {
            let root = root();
            std::fs::write(root.path().join("shards/0/incarnations").join(name), b"1").unwrap();
            assert!(Reservations::inspect(root.path(), 0).is_err());
        }
        let root = root();
        let claim = root.path().join("shards/0/incarnations/1");
        std::fs::write(&claim, [0; 65]).unwrap();
        assert!(Reservations::inspect(root.path(), 0).is_err());
        std::fs::remove_file(&claim).unwrap();
        symlink(root.path().join("shards"), &claim).unwrap();
        assert!(Reservations::inspect(root.path(), 0).is_err());
        std::fs::remove_file(&claim).unwrap();
        std::fs::create_dir(&claim).unwrap();
        assert!(Reservations::inspect(root.path(), 0).is_err());
    }
}
