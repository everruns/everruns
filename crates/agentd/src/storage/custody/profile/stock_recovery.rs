//! Managed-host recovery publication from a captured, preserved donor. A copied profile is
//! never repaired by editing inode numbers: the current catalogue handoff and a
//! fresh sealed seed are verified under real process, actor and cache leases.
use super::super::{CustodyOwner, legacy_source::StockQuiescence};
use super::profile_publication::{ProfileUpdate, read};
use super::*;
use std::os::unix::fs::OpenOptionsExt;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cache {
    dev: u64,
    ino: u64,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    owner: uuid::Uuid,
    incarnation: u64,
    source: String,
    identity: ([u8; 16], i64, [u8; 32], [u8; 12], u64),
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: u8,
    operation: uuid::Uuid,
    store_uri: String,
    logical_store: String,
    cache: Cache,
    recovery: Recovery,
}
pub(super) struct StockRecovery {
    active: NativeActivation,
    owner: StockQuiescence,
    actor: CustodyOwner,
    _local: File,
    data: PathBuf,
    update: ProfileUpdate,
    pending: Option<(File, (u64, u64))>,
}
impl NativeActivation {
    pub(super) async fn verify_stock_recovery(
        self,
        data: &Path,
        lease: StockQuiescence,
        store_uri: &str,
        max_bytes: u64,
    ) -> anyhow::Result<StockRecovery> {
        lease.require_data(data)?;
        let device = std::fs::symlink_metadata(data)?.dev();
        for relative in ["store", "agentd", "agentd/node"] {
            let meta = std::fs::symlink_metadata(data.join(relative))?;
            anyhow::ensure!(
                meta.is_dir() && !meta.file_type().is_symlink() && meta.dev() == device,
                "stock recovery layout crosses a symlink or volume"
            );
        }
        anyhow::ensure!(
            self.verified_seeds == 1 && self.primary.writer_version == 2,
            "stock recovery requires one qualified native-v2 seed"
        );
        let (container, cadence, version) = options(store_uri)?;
        anyhow::ensure!(
            version == 2
                && cadence == self.primary.cadence
                && store_uri.len() <= 512
                && !store_uri.contains('%'),
            "stock recovery profile differs from verified options"
        );
        let leaf = container
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or_else(|| anyhow::anyhow!("stock recovery namespace missing"))?;
        let operation: uuid::Uuid = leaf
            .strip_prefix(".native-v2-")
            .ok_or_else(|| anyhow::anyhow!("stock recovery namespace is not canonical"))?
            .parse()?;
        anyhow::ensure!(
            container.parent() == Some(Path::new("/data/store"))
                && leaf == format!(".native-v2-{operation}"),
            "stock recovery must remain inside the existing backed-up store"
        );
        let root = self.primary.raw.local_root()?;
        let actual = std::fs::symlink_metadata(&root)?;
        let named = std::fs::symlink_metadata(data.join("store").join(leaf))?;
        anyhow::ensure!(
            named.is_dir()
                && !named.file_type().is_symlink()
                && (named.dev(), named.ino()) == (actual.dev(), actual.ino()),
            "stock recovery refers to another native root"
        );
        self.primary.catalog.require_profile(2)?;
        self.primary.catalog.require_store(&self.primary.raw)?;
        let status = self.primary.status(0).await?;
        anyhow::ensure!(
            status.initialized
                && !status.paused
                && status.last_handoff.as_ref() == Some(&self.handoff)
                && status.incarnation == self.handoff.incarnation,
            "stock recovery handoff has been superseded"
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
            "stock recovery requires the existing single voter"
        );
        let address: std::net::SocketAddr = members[&1].parse()?;
        anyhow::ensure!(
            address.ip().is_loopback() && address.port() > 0,
            "stock recovery endpoint is not loopback"
        );
        let actor = self
            .primary
            .catalog
            .clone()
            .scoped(0, status.incarnation)
            .actor(1)
            .await?;
        let current = self.primary.status(0).await?;
        anyhow::ensure!(
            current == status,
            "stock recovery changed while acquiring its real actor lease"
        );
        let identity = actor.token().local_identity();
        let cache = data.join("agentd/node");
        let local = super::super::node::local(&cache, identity)?;
        let copy = self
            .primary
            .raw
            .snapshot_copies(0)
            .await?
            .into_iter()
            .find(|copy| copy.key.as_ref() == self.handoff.source)
            .ok_or_else(|| anyhow::anyhow!("stock recovery selected base absent"))?;
        let meta = super::super::catalog::verify_unstarted_rebuild_cache(
            &cache,
            &copy,
            self.handoff.owner,
            1,
            max_bytes,
        )?;
        let membership = meta.last_membership.membership();
        anyhow::ensure!(
            membership.voter_ids().collect::<Vec<_>>() == vec![1]
                && membership
                    .nodes()
                    .map(|(id, node)| (*id, node.addr.clone()))
                    .collect::<BTreeMap<_, _>>()
                    == *members,
            "stock recovery topology differs from sealed membership"
        );
        let previous = read(&data.join("store/.native-profile-v1.json"), 4096)?;
        let previous: serde_json::Value = serde_json::from_slice(&previous)?;
        let logical = hex::encode(identity.0);
        anyhow::ensure!(
            previous["logical_store"].as_str() == Some(logical.as_str())
                && previous["store_uri"].as_str() == Some(store_uri)
                && previous["operation"].as_str() == Some(operation.to_string().as_str())
                && matches!(previous["version"].as_u64(), Some(1 | 2)),
            "stock recovery cannot replace a foreign profile"
        );
        let cache_meta = std::fs::symlink_metadata(&cache)?;
        let record = Selection {
            version: 2,
            operation,
            store_uri: store_uri.to_owned(),
            logical_store: logical,
            cache: Cache {
                dev: cache_meta.dev(),
                ino: cache_meta.ino(),
            },
            recovery: Recovery {
                owner: self.handoff.owner,
                incarnation: status.incarnation,
                source: self.handoff.source.clone(),
                identity,
            },
        };
        let pending_path = root.join(".native-preparation-pending");
        let pending = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&pending_path)
        {
            Ok(file) => {
                anyhow::ensure!(
                    read(&pending_path, 128)? == b"captured-native-domain-staging-v1\n",
                    "stock recovery pending marker is not the captured-domain preparation"
                );
                let meta = file.metadata()?;
                Some((file, (meta.dev(), meta.ino())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        // A completed publication may be re-attested only through its exact
        // immutable journal, never from an absent marker plus copied profile.
        if pending.is_none() {
            anyhow::ensure!(
                previous["version"] == 2
                    && previous["recovery"]["owner"].as_str()
                        == Some(self.handoff.owner.to_string().as_str()),
                "stock recovery lacks pending state or its completed owner"
            );
        }
        let update = ProfileUpdate::prepare(
            data,
            &lease,
            self.handoff.owner,
            serde_json::to_vec(&record)?,
        )?;
        actor.check_owned()?;
        lease.require_data(data)?;
        Ok(StockRecovery {
            active: self,
            owner: lease,
            actor,
            _local: local,
            data: data.to_owned(),
            update,
            pending,
        })
    }
}
impl StockRecovery {
    pub(super) fn publish(self, interrupt: bool) -> anyhow::Result<NativePrimary> {
        self.owner.require_data(&self.data)?;
        self.actor.check_owned()?;
        self.update.commit(&self.owner, interrupt)?;
        let root = self.active.primary.raw.local_root()?;
        if let Some((file, expected)) = &self.pending {
            let path = root.join(".native-preparation-pending");
            let named = std::fs::symlink_metadata(&path)?;
            let held = file.metadata()?;
            anyhow::ensure!(
                !named.file_type().is_symlink()
                    && (named.dev(), named.ino()) == *expected
                    && (held.dev(), held.ino()) == *expected,
                "stock recovery pending marker changed"
            );
            std::fs::remove_file(path)?;
            File::open(root)?.sync_all()?;
        }
        self.owner.require_data(&self.data)?;
        self.actor.check_owned()?;
        Ok(self.active.primary)
    }
}
