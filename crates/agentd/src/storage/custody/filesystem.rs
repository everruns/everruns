//! A native local lock/fsync contract cannot be silently extended to NFS or
//! another unqualified mount because its URL happened to use file://.
use std::fs::File;
use std::os::fd::AsRawFd;

/// Fresh unprivileged availability on the already opened native volume.
pub(super) fn free_bytes(file: &File) -> anyhow::Result<u64> {
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // A live descriptor and correctly sized output; only inspect after success.
    if unsafe { libc::fstatvfs(file.as_raw_fd(), stat.as_mut_ptr()) } == -1 {
        return Err(std::io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    let unit = if stat.f_frsize == 0 {
        stat.f_bsize
    } else {
        stat.f_frsize
    };
    let bytes = u128::from(stat.f_bavail) * u128::from(unit);
    u64::try_from(bytes).map_err(Into::into)
}

pub(super) fn require_native(file: &File) -> anyhow::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        let result = unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) };
        if result == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        let stat = unsafe { stat.assume_init() };
        #[cfg(target_os = "linux")]
        let supported = matches!(stat.f_type as u64,0x58465342|0xEF53|0x9123683E)
            // Hosted disposable fixtures may live on a container overlay;
            // this is not a qualification of an overlay primary in service.
            || (cfg!(test) && stat.f_type as u64==0x794c7630);
        #[cfg(target_os = "macos")]
        let supported = {
            let name = stat.f_fstypename.map(|byte| byte as u8);
            let end = name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(name.len());
            matches!(&name[..end], b"apfs" | b"hfs")
        };
        anyhow::ensure!(
            supported,
            "custody requires a qualified native local filesystem; remote/NFS is not enabled"
        );
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = file;
        anyhow::bail!("custody filesystem contract is unqualified on this platform")
    }
}
