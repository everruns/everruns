//! The native writer uses the same private leased scratch file as ordinary
//! immutable publication. Standalone/legacy writer staging stays unchanged.
use std::{fs::File, path::Path};

pub(super) struct Lease {
    directory: Option<tempfile::TempDir>,
    _lease: File,
    #[cfg(unix)]
    scratch: Option<crate::storage::custody::Scratch>,
    #[cfg(test)]
    path: std::path::PathBuf,
}
impl Lease {
    pub(super) fn sync(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        if let Some(scratch) = &self.scratch {
            return scratch.sync_parent();
        }
        if let Some(directory) = &self.directory {
            File::open(directory.path())?.sync_all()?;
        }
        Ok(())
    }
    pub(super) fn close(self) -> anyhow::Result<()> {
        #[cfg(unix)]
        if let Some(scratch) = self.scratch {
            return scratch.finish();
        }
        if let Some(directory) = self.directory {
            directory.close()?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn abandon(self) -> std::path::PathBuf {
        #[cfg(unix)]
        if let Some(scratch) = self.scratch {
            scratch.abandon();
            return self.path;
        }
        self.directory.unwrap().keep()
    }
}

pub(super) fn prepare(
    root: &Path,
    #[cfg(unix)] scratch: Option<crate::storage::custody::Scratch>,
) -> anyhow::Result<(Lease, File, String)> {
    #[cfg(unix)]
    if let Some(scratch) = scratch {
        scratch.check_root(root)?;
        let file = scratch.file().try_clone()?;
        let lease = scratch.file().try_clone()?;
        let relative = scratch.relative().to_owned();
        return Ok((
            Lease {
                directory: None,
                _lease: lease,
                #[cfg(test)]
                path: root.join(&relative),
                scratch: Some(scratch),
            },
            file,
            relative,
        ));
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".archive-stage-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir_in(root)?;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lease = options.open(directory.path().join(super::STAGING_LEASE))?;
    lease.lock()?;
    lease.sync_all()?;
    File::open(directory.path())?.sync_all()?;
    File::open(root)?.sync_all()?;
    let file = options.open(directory.path().join("snapshot"))?;
    let name = directory
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow::anyhow!("invalid archive staging directory"))?;
    let relative = format!("{name}/snapshot");
    Ok((
        Lease {
            #[cfg(test)]
            path: directory.path().to_owned(),
            directory: Some(directory),
            _lease: lease,
            #[cfg(unix)]
            scratch: None,
        },
        file,
        relative,
    ))
}
