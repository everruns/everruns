//! Recheck an activated but never-started recovery seed before stock host
//! publication. Caller retains its real actor/cache/process leases. This grants
//! no writer authority and cannot rebind a copied host or clear pending state.
use super::*;

pub(in crate::storage::custody) fn verify_unstarted_rebuild_cache(
    path: &Path,
    copy: &SnapshotCopy,
    owner: Uuid,
    node: u64,
    max_full_bytes: u64,
) -> anyhow::Result<crate::sm::Meta> {
    anyhow::ensure!(
        node > 0 && max_full_bytes > 0 && max_full_bytes <= 16 << 30,
        "recovery seed verification bounds invalid"
    );
    let directory = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        directory.is_dir() && !directory.file_type().is_symlink() && directory.mode() & 0o077 == 0,
        "recovery seed directory is not private"
    );
    check_layout(path, max_full_bytes)?;
    for name in [
        "native-rebuild-seed-v1.json.tmp",
        "snapshots/current.snap.tmp",
        "wal/meta.json.tmp",
    ] {
        anyhow::ensure!(
            !path.join(name).try_exists()?,
            "recovery seed has unresolved control; preserve it"
        );
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join("native-rebuild-seed-v1.json"))?;
    let control = file.metadata()?;
    anyhow::ensure!(
        control.is_file()
            && control.mode() & 0o077 == 0
            && control.len() <= 4096
            && control.uid() == directory.uid(),
        "recovery seed marker is not owned/private/bounded"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= 4096,
        "recovery seed marker grew beyond bound"
    );
    let marker: Marker = serde_json::from_slice(&bytes)?;
    let sha = content_sha(copy)?;
    anyhow::ensure!(
        marker.version == 1
            && marker.owner == owner
            && marker.node == node
            && marker.source == copy.key.as_ref()
            && marker.sha == sha
            && marker.body_bytes <= max_full_bytes,
        "recovery seed belongs to another source or handoff"
    );
    let current = path.join("snapshots/current.snap");
    let full_bytes = std::fs::symlink_metadata(&current)?.len();
    anyhow::ensure!(
        full_bytes <= max_full_bytes,
        "recovery seed exceeds byte bound"
    );
    verify_snapshot(&current, full_bytes, sha)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&current)?;
    let mut header = Vec::new();
    std::io::BufReader::with_capacity(64 << 10, file)
        .take((64 << 10) + 1)
        .read_until(b'\n', &mut header)?;
    anyhow::ensure!(
        header.len() <= 64 << 10 && header.last() == Some(&b'\n'),
        "recovery seed header is not bounded"
    );
    #[derive(serde::Deserialize)]
    struct Seal {
        agentd_snapshot_format: u8,
        agentd_snapshot_protocol: u32,
        agentd_snapshot_len: u64,
    }
    let seal: Seal = serde_json::from_slice(&header)?;
    let meta: crate::sm::Meta = serde_json::from_slice(&header)?;
    let log = meta
        .last_log_id
        .ok_or_else(|| anyhow::anyhow!("recovery seed has no boundary"))?;
    anyhow::ensure!(
        seal.agentd_snapshot_format == 2
            && seal.agentd_snapshot_protocol == 1
            && seal.agentd_snapshot_len == marker.body_bytes
            && marker.body_bytes.checked_add(header.len() as u64) == Some(full_bytes)
            && meta.snapshot_id == owner.to_string()
            && log.index == copy.index
            && log.leader_id.term.checked_add(1) == Some(marker.vote_term),
        "recovery seed metadata differs from its selected source"
    );
    unstarted_wal(path, crate::types::Vote::new(marker.vote_term, node))?;
    let after = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        after.is_dir()
            && !after.file_type().is_symlink()
            && (after.dev(), after.ino()) == (directory.dev(), directory.ino()),
        "recovery seed directory changed"
    );
    Ok(meta)
}
