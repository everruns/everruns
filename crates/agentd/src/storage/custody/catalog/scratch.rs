use super::*;
use std::os::unix::fs::MetadataExt;

impl Gate {
    pub(in crate::storage::custody) fn require_root_file(&self, root: &File) -> anyhow::Result<()> {
        self.identity()?;
        self.anchors.require_root(root)
    }
    pub(in crate::storage::custody) fn scratch_directory(
        &self,
    ) -> anyhow::Result<(File, PathBuf, (u64, u64))> {
        self.identity()?;
        let path = self.directory.join(super::super::scratch::DIRECTORY);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let meta = file.metadata()?;
        anyhow::ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "scratch namespace must be private"
        );
        Ok((file, path, self.anchors.root_identity()))
    }
}
