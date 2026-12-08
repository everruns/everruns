//! `fsdmount --server URL [--uid N --gid N] MOUNTPOINT`
//!
//! Mounts a session's files at MOUNTPOINT and serves them until unmounted.
//! The token comes from `FSDMOUNT_TOKEN`, or from the file named by
//! `FSDMOUNT_TOKEN_FILE`, read again on every request (the executor writes
//! a fresh token there before the old one expires), never from the command
//! line, where `ps` would show it.
//!
//! Decision: run as root (`sudo fsdmount ...`) with `allow_other`, and report
//! every node as owned by `--uid`/`--gid` (the sandbox user), so the agent's
//! shell can read and write without `user_allow_other` in /etc/fuse.conf.

use std::process::ExitCode;

use fsdmount::Fs;
use fsdmount::fuse::{Mount, Owner};
use fsdmount::remote::{Http, Token};

#[derive(Debug)]
struct Args {
    server: String,
    uid: u32,
    gid: u32,
    mountpoint: String,
}

const USAGE: &str = "usage: fsdmount --server URL [--uid N] [--gid N] MOUNTPOINT";

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut server, mut uid, mut gid, mut mountpoint) = (None, 0, 0, None);
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or(format!("{flag} needs a value"));
        match arg.as_str() {
            "--server" => server = Some(value("--server")?),
            "--uid" => uid = value("--uid")?.parse().map_err(|_| "--uid is a number")?,
            "--gid" => gid = value("--gid")?.parse().map_err(|_| "--gid is a number")?,
            "-h" | "--help" => return Err(USAGE.into()),
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => mountpoint = Some(other.to_string()),
        }
    }
    Ok(Args {
        server: server.ok_or("--server is required")?,
        uid,
        gid,
        mountpoint: mountpoint.ok_or("MOUNTPOINT is required")?,
    })
}

fn token() -> Result<Token, String> {
    if let Ok(token) = std::env::var("FSDMOUNT_TOKEN") {
        return Ok(Token::Static(token.trim().to_string()));
    }
    let file = std::env::var("FSDMOUNT_TOKEN_FILE")
        .map_err(|_| "set FSDMOUNT_TOKEN or FSDMOUNT_TOKEN_FILE")?;
    std::fs::metadata(&file).map_err(|error| format!("read {file}: {error}"))?;
    Ok(Token::File(file.into()))
}

fn run() -> Result<(), String> {
    let args = parse(std::env::args().skip(1))?;
    let remote = Http::with_token(&args.server, token()?).map_err(|error| error.message)?;
    let fs = Fs::new(remote);
    // Fail before mounting when the service or the token is wrong, so the
    // provider sees a clear error instead of a folder that answers EIO.
    fs.readdir(fsdmount::ROOT)
        .map_err(|errno| format!("file service refused the first listing (errno {errno})"))?;
    let mount = Mount {
        fs,
        owner: Owner {
            uid: args.uid,
            gid: args.gid,
        },
    };
    let mut config = fuser::Config::default();
    config.mount_options = vec![
        fuser::MountOption::FSName("fsd".into()),
        fuser::MountOption::Subtype("fsd".into()),
        fuser::MountOption::DefaultPermissions,
        fuser::MountOption::NoDev,
        fuser::MountOption::NoSuid,
    ];
    config.acl = fuser::SessionACL::All;
    config.n_threads = Some(4);
    fuser::mount(mount, &args.mountpoint, &config).map_err(|error| format!("mount: {error}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("fsdmount: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags_and_mountpoint() {
        let parsed = args(&[
            "--server",
            "https://f",
            "--uid",
            "1000",
            "--gid",
            "1001",
            "/m",
        ])
        .unwrap();
        assert_eq!(
            (
                parsed.server.as_str(),
                parsed.uid,
                parsed.gid,
                parsed.mountpoint.as_str()
            ),
            ("https://f", 1000, 1001, "/m")
        );
    }

    #[test]
    fn refuses_missing_or_unknown() {
        assert!(args(&["/m"]).unwrap_err().contains("--server"));
        assert!(args(&["--server", "x"]).unwrap_err().contains("MOUNTPOINT"));
        assert!(
            args(&["--server", "x", "--bogus", "/m"])
                .unwrap_err()
                .contains("--bogus")
        );
        assert!(args(&["--server", "x", "--uid", "me", "/m"]).is_err());
    }
}
