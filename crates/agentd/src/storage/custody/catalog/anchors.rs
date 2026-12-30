//! Logical UUIDs survive an explicit restore/copy; live native handles do not
//! silently rebind to its new lock/database inode domain.
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Id {
    device: u64,
    inode: u64,
}
impl Id {
    fn metadata(meta: &std::fs::Metadata, directory: bool) -> anyhow::Result<Self> {
        anyhow::ensure!(
            if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
            "native custody anchor has wrong type"
        );
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
    fn capture(path: &Path, directory: bool) -> anyhow::Result<Self> {
        let before = Self::metadata(&std::fs::symlink_metadata(path)?, directory)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(
                libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | if directory {
                        libc::O_DIRECTORY
                    } else {
                        libc::O_NONBLOCK
                    },
            )
            .open(path)?;
        let opened = Self::metadata(&file.metadata()?, directory)?;
        anyhow::ensure!(
            opened == before,
            "native custody anchor changed while opening"
        );
        Ok(opened)
    }
    fn check(self, path: &Path, directory: bool) -> anyhow::Result<()> {
        anyhow::ensure!(
            self == Self::metadata(&std::fs::symlink_metadata(path)?, directory)?,
            "native custody anchor replaced; reopen explicitly"
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Anchors {
    root: Id,
    directory: Id,
    gate: Id,
    database: Id,
    dispatch: Id,
    actors: Id,
    scratch: Id,
}
impl Anchors {
    pub(super) fn capture(directory: &Path) -> anyhow::Result<Self> {
        let parent = directory
            .parent()
            .ok_or_else(|| anyhow::anyhow!("custody root absent"))?;
        let root = Id::capture(parent, true)?;
        super::super::filesystem::require_native(&File::open(parent)?)?;
        let value = Self {
            root,
            directory: Id::capture(directory, true)?,
            gate: Id::capture(&directory.join("gate"), false)?,
            database: Id::capture(&directory.join("catalog.db"), false)?,
            dispatch: Id::capture(&directory.join("dispatch"), true)?,
            actors: Id::capture(&directory.join("actors"), true)?,
            scratch: Id::capture(&directory.join(super::super::scratch::DIRECTORY), true)?,
        };
        anyhow::ensure!(
            [
                value.directory,
                value.gate,
                value.database,
                value.dispatch,
                value.actors,
                value.scratch
            ]
            .iter()
            .all(|id| id.device == root.device),
            "custody metadata crosses its native filesystem"
        );
        Ok(value)
    }
    pub(super) fn check(self, directory: &Path) -> anyhow::Result<()> {
        self.root.check(
            directory
                .parent()
                .ok_or_else(|| anyhow::anyhow!("custody root absent"))?,
            true,
        )?;
        self.directory.check(directory, true)?;
        self.gate.check(&directory.join("gate"), false)?;
        self.database.check(&directory.join("catalog.db"), false)?;
        self.dispatch.check(&directory.join("dispatch"), true)?;
        self.actors.check(&directory.join("actors"), true)?;
        self.scratch
            .check(&directory.join(super::super::scratch::DIRECTORY), true)
    }

    pub(super) fn root_identity(self) -> (u64, u64) {
        (self.root.device, self.root.inode)
    }

    pub(super) fn require_root(self, file: &File) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.root == Id::metadata(&file.metadata()?, true)?,
            "custody object root differs"
        );
        Ok(())
    }

    pub(super) fn fingerprint(self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"everruns.native.actor-domain.v1\0");
        for id in [
            self.root,
            self.directory,
            self.gate,
            self.database,
            self.dispatch,
            self.actors,
            self.scratch,
        ] {
            hash.update(id.device.to_le_bytes());
            hash.update(id.inode.to_le_bytes());
        }
        hash.finalize().into()
    }
}
