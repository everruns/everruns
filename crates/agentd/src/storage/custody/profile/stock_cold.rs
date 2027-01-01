//! Explicit isolated stock recovery from a preserved captured donor. This is
//! not a live failover: operators must fence the original writer independently.
//! The new physical domain preserves every logical/ambiguous historical root.
use super::super::{NativeBackupReader, legacy_source::StockQuiescence, migration_clone};
use super::profile_publication::read;
use super::*;

#[derive(serde::Deserialize)]
struct Selection {
    operation: uuid::Uuid,
    store_uri: String,
    logical_store: String,
}
#[derive(serde::Serialize)]
pub struct StockRecoveryReceipt {
    pub previous_incarnation: u64,
    pub incarnation: u64,
    pub last_index: u64,
    pub at_ms: Option<i64>,
    pub configuration_complete: bool,
    pub application_ready: bool,
}
impl NativePrimary {
    /// `data` contains the restored database/blobs/topology and old profile,
    /// but no old node cache or copied coordinator. `donor` and its captured
    /// catalogue remain immutable and separate. Publication never starts work.
    pub async fn recover_stock(
        data: &Path,
        donor: &Path,
        capture: &Path,
        expected_incarnation: u64,
        max_body_bytes: u64,
        at_ms: Option<i64>,
    ) -> anyhow::Result<StockRecoveryReceipt> {
        anyhow::ensure!(
            (1..=1u64 << 30).contains(&max_body_bytes),
            "stock recovery body bound is invalid"
        );
        let lease = StockQuiescence::acquire(data)?;
        let data = data.canonicalize()?;
        let record: Selection =
            serde_json::from_slice(&read(&data.join("store/.native-profile-v1.json"), 4096)?)?;
        let (container, cadence, version) = options(&record.store_uri)?;
        let leaf = format!(".native-v2-{}", record.operation);
        anyhow::ensure!(
            version == 2
                && container == Path::new("/data/store").join(&leaf)
                && record.store_uri.len() <= 512
                && !record.store_uri.contains('%'),
            "stock recovery selection is not canonical"
        );
        let root = data.join("store").join(leaf);
        anyhow::ensure!(
            !root.try_exists()?,
            "stock cold recovery never overwrites an earlier preparation"
        );
        let cache = data.join("agentd/node");
        let cache_meta = std::fs::symlink_metadata(&cache)?;
        anyhow::ensure!(
            cache_meta.is_dir()
                && !cache_meta.file_type().is_symlink()
                && cache_meta.mode() & 0o077 == 0
                && std::fs::read_dir(&cache)?.next().is_none(),
            "stock cold recovery requires a fresh private empty cache"
        );
        let topology: crate::cluster::Topology =
            serde_json::from_slice(&read(&data.join("agentd/topology.json"), 64 << 10)?)?;
        let members = topology
            .shards
            .get(&0)
            .ok_or_else(|| anyhow::anyhow!("stock recovery shard missing"))?;
        anyhow::ensure!(
            topology.directory_shard == 0
                && topology.shards.len() == 1
                && members.len() == 1
                && members.contains_key(&1),
            "stock cold recovery requires the existing single voter"
        );
        let reader = NativeBackupReader::open(donor, capture)?;
        anyhow::ensure!(
            reader.receipt.logical_store == record.logical_store,
            "stock backup identity differs from host selection"
        );
        std::fs::DirBuilder::new().mode(0o700).create(&root)?;
        let from = donor.to_owned();
        let to = root.clone();
        let held = lease.clone();
        tokio::task::spawn_blocking(move || {
            held.check()?;
            migration_clone::cow_tree_into(
                &from,
                &to,
                &[".custody", ".native-preparation-pending"],
                200_000,
                200 << 30,
            )?;
            held.check()
        })
        .await??;
        let primary = NativePrimary {
            raw: Store::native_local(&root)?,
            catalog: reader.stage_catalogue(&root)?,
            cadence,
            writer_version: 2,
        };
        let status = primary.status(0).await?;
        anyhow::ensure!(
            status.incarnation == expected_incarnation,
            "captured source generation differs from the recovery plan"
        );
        let recovery = if status.paused {
            primary.resume(0).await?
        } else {
            primary.pause(0).await?
        };
        let prepared = match at_ms {
            Some(at) => recovery.prepare_at(members, max_body_bytes, at).await?,
            None => recovery.prepare(members, max_body_bytes).await?,
        };
        let active = prepared
            .seed(&BTreeMap::from([(1, cache)]))
            .await?
            .activate()
            .await?;
        let receipt = StockRecoveryReceipt {
            previous_incarnation: active.handoff.previous_incarnation,
            incarnation: active.handoff.incarnation,
            last_index: active.handoff.log_index,
            at_ms: active.handoff.selected_at_ms,
            configuration_complete: true,
            application_ready: false,
        };
        active
            .verify_stock_recovery(&data, lease, &record.store_uri, max_body_bytes)
            .await?
            .publish(false)?;
        Ok(receipt)
    }
}
