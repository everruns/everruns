//! Restore command routing. Native recovery must use its custody handoff,
//! never the legacy writer against a guarded Store. Copy/rebind and legacy
//! migration remain separate explicit gates; a dry run cannot authorize either.
use super::*;

/// What the `restore` command restores from.
pub(super) struct RestorePoint {
    pub(super) at: Option<i64>,
    pub(super) survivor: Option<PathBuf>,
    pub(super) incarnation: Option<u64>,
    pub(super) native_max_body_bytes: Option<u64>,
    pub(super) native_expected_incarnation: Option<u64>,
}

/// Pure argument checks run before opening metadata or writing single-node seed files.
pub(super) fn validate_options(
    native: bool,
    point: &RestorePoint,
    dry_run: bool,
) -> anyhow::Result<()> {
    if !native {
        anyhow::ensure!(
            point.native_max_body_bytes.is_none() && point.native_expected_incarnation.is_none(),
            "native body bound requires the native profile"
        );
        return Ok(());
    }
    anyhow::ensure!(
        point.survivor.is_none() && point.incarnation.is_none(),
        "native CLI recovery cannot use a legacy survivor or external seed"
    );
    if dry_run {
        return Ok(());
    }
    let bound = point.native_max_body_bytes.ok_or_else(|| {
        anyhow::anyhow!(
            "native recovery requires --native-max-body-bytes from a measured capacity plan"
        )
    })?;
    anyhow::ensure!(
        (1..=(16u64 << 30) - (64 << 10)).contains(&bound),
        "native recovery body bound outside reader limit"
    );
    anyhow::ensure!(
        point.native_expected_incarnation.is_some(),
        "native recovery requires --native-expected-incarnation from the frozen source plan"
    );
    Ok(())
}

/// The `restore` command: a dry run, a rebuild, or seeding nodes of a
/// rebuilt incarnation.
pub(super) async fn restore(
    store: &crate::store::Store,
    topology: &TopologySource,
    shard: ShardId,
    local: &std::collections::BTreeMap<NodeId, PathBuf>,
    point: RestorePoint,
    dry_run: bool,
) -> anyhow::Result<serde_json::Value> {
    validate_options(store.native_profile.is_some(), &point, dry_run)?;
    let RestorePoint {
        at,
        survivor,
        incarnation,
        native_max_body_bytes,
        native_expected_incarnation,
    } = point;
    if let Some(primary) = &store.native_profile {
        return native(
            primary,
            topology,
            shard,
            local,
            RestorePoint {
                at,
                survivor,
                incarnation,
                native_max_body_bytes,
                native_expected_incarnation,
            },
            dry_run,
        )
        .await;
    }
    anyhow::ensure!(
        native_max_body_bytes.is_none(),
        "native body bound requires the native profile"
    );
    if dry_run {
        let found = match &survivor {
            Some(dir) => crate::restore::with_survivor(store, shard, dir).await?,
            None => crate::restore::state_at(store, shard, at).await?,
        };
        return Ok(serde_json::json!({
            "shard": shard,
            "from": found.from.map(|c| serde_json::json!({ "incarnation": c.inc, "index": c.index })),
            "last_index": found.last,
            "clock_ms": found.state.clock_ms,
            "sessions": found.state.sessions.len(),
            "replayed": found.replayed,
            "from_survivor": found.from_survivor,
        }));
    }
    if local.is_empty() {
        anyhow::bail!("name the nodes on this machine with --node <id>=<dir>");
    }
    if let Some(incarnation) = incarnation {
        let mut seeded = serde_json::Map::new();
        for (node, dir) in local {
            let index = crate::restore::seed(store, shard, incarnation, *node, dir).await?;
            seeded.insert(node.to_string(), index.into());
        }
        return Ok(
            serde_json::json!({ "shard": shard, "incarnation": incarnation, "seeded": seeded }),
        );
    }
    let members = topology
        .read()?
        .shards
        .get(&shard)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("shard {shard} not in topology"))?;
    let rebuilt =
        crate::restore::rebuild(store, shard, &members, local, at, survivor.as_deref()).await?;
    Ok(serde_json::to_value(rebuilt)?)
}

async fn native(
    primary: &crate::NativePrimary,
    topology: &TopologySource,
    shard: ShardId,
    local: &BTreeMap<NodeId, PathBuf>,
    point: RestorePoint,
    dry_run: bool,
) -> anyhow::Result<serde_json::Value> {
    if dry_run {
        let found = match point.at {
            Some(at) => crate::restore::state_at(&primary.view()?, shard, Some(at)).await?,
            None => primary.inspect_prefix(shard).await?,
        };
        return Ok(serde_json::json!({
            "shard": shard,
            "profile": format!("native-v{}", primary.writer_version()),
            "incarnation": found.state.incarnation,
            "last_index": found.last,
            "clock_ms": found.state.clock_ms,
            "sessions": found.state.sessions.len(),
            "replayed": found.replayed,
            "partial_assemblies": found.state.parts.len(),
            "activation_authorized": false,
        }));
    }
    let bound = point
        .native_max_body_bytes
        .ok_or_else(|| anyhow::anyhow!("native body bound absent"))?;
    let members = topology
        .read()?
        .shards
        .get(&shard)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("shard {shard} not in topology"))?;
    anyhow::ensure!(
        !local.is_empty()
            && local.keys().eq(members.keys())
            && local.values().all(|path| path.is_absolute()),
        "native recovery needs every target voter at a fresh absolute private cache"
    );
    let status = primary.status(shard).await?;
    anyhow::ensure!(
        Some(status.incarnation) == point.native_expected_incarnation,
        "native source incarnation changed; inspect the last handoff before any retry"
    );
    if !status.paused {
        // Prepare only empty local caches before the one-way durable pause.
        // Interrupted owned seeds are checked by the native seed protocol on resume.
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        for path in local.values() {
            match std::fs::symlink_metadata(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::DirBuilder::new().mode(0o700).create(path)?;
                }
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
            let meta = std::fs::symlink_metadata(path)?;
            // SAFETY: geteuid has no arguments or pointer preconditions.
            let uid = unsafe { libc::geteuid() };
            anyhow::ensure!(
                meta.is_dir()
                    && !meta.file_type().is_symlink()
                    && meta.uid() == uid
                    && meta.mode() & 0o077 == 0
                    && std::fs::read_dir(path)?.next().is_none(),
                "native recovery target must be an owned private empty cache"
            );
        }
    }
    // Never fall back to the legacy writer or recreate missing native metadata.
    // A copied/replaced actor domain still fails the ordinary custody checks.
    let recovery = if status.paused {
        primary.resume(shard).await?
    } else {
        primary.pause(shard).await?
    };
    let prepared = match point.at {
        Some(at) => recovery.prepare_at(&members, bound, at).await?,
        None => recovery.prepare(&members, bound).await?,
    };
    let active = prepared.seed(local).await?.activate().await?;
    Ok(serde_json::json!({
        "shard": shard,
        "profile": format!("native-v{}", primary.writer_version()),
        "at_ms": active.handoff.selected_at_ms,
        "previous_incarnation": active.handoff.previous_incarnation,
        "incarnation": active.handoff.incarnation,
        "last_index": active.handoff.log_index,
        "verified_seeds": active.verified_seeds,
        "excluded_partial_assemblies": active.handoff.excluded_partial_assemblies,
        "handoff_owner": active.handoff.owner,
        "ready": false,
    }))
}

#[cfg(test)]
mod tests;
