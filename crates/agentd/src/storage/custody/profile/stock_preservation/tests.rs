use super::*;
use std::os::unix::fs::PermissionsExt;

fn fixture() -> (tempfile::TempDir, uuid::Uuid, PathBuf) {
    let data = tempfile::tempdir().unwrap();
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
    for dir in ["store", "store/shards", "agentd", "agentd/node"] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(data.path().join(dir))
            .unwrap();
    }
    std::fs::write(
        data.path().join("agentd/node/original"),
        b"rollback fixture",
    )
    .unwrap();
    let operation = uuid::Uuid::new_v4();
    let target = data.path().join(format!("store/.native-v2-{operation}"));
    let primary = NativePrimary::initialize_empty(&format!(
        "native-v2+{}",
        url::Url::from_directory_path(&target).unwrap()
    ))
    .unwrap();
    drop(primary);
    let pending = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target.join(".native-preparation-pending"))
        .unwrap();
    use std::io::Write;
    (&pending).write_all(b"legacy-migration-v1\n").unwrap();
    pending.sync_all().unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(data.path().join(format!("agentd/.native-node-{operation}")))
        .unwrap();
    (data, operation, target)
}
fn saved(data: &Path, operation: uuid::Uuid) -> PathBuf {
    data.join(format!("store/shards/.native-preparations/{operation}"))
}

#[test]
fn preservation_keeps_every_inode_and_resumes_only_the_journalled_rename() {
    let (data, operation, target) = fixture();
    let original = identity(&data.path().join("agentd/node")).unwrap();
    let target_id = identity(&target).unwrap();
    let seed = data.path().join(format!("agentd/.native-node-{operation}"));
    let seed_id = identity(&seed).unwrap();
    assert!(preserve(data.path(), operation, true).is_err());
    assert!(!target.exists());
    assert!(seed.exists());
    assert_eq!(
        identity(&saved(data.path(), operation).join("target")).unwrap(),
        target_id
    );
    NativePrimary::preserve_stock_preparation(data.path(), operation).unwrap();
    assert!(!seed.exists());
    assert_eq!(
        identity(&saved(data.path(), operation).join("seed")).unwrap(),
        seed_id
    );
    assert_eq!(
        identity(&data.path().join("agentd/node")).unwrap(),
        original
    );
    assert_eq!(
        std::fs::read(data.path().join("agentd/node/original")).unwrap(),
        b"rollback fixture"
    );
    NativePrimary::preserve_stock_preparation(data.path(), operation).unwrap();
    assert!(!data.path().join("store/.native-profile-v1.json").exists());
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(saved(data.path(), operation).join("target")).unwrap()
    );
    assert!(
        NativePrimary::open(&uri).is_err(),
        "preserved candidate must stay unstartable"
    );
}

#[test]
fn preservation_refuses_running_writer_backup_started_seed_handoff_and_symlink() {
    for refusal in [
        "running",
        "backup",
        "seed",
        "handoff",
        "selection",
        "native-cache",
        "marker",
        "symlink",
        "physical-file",
    ] {
        let (data, operation, target) = fixture();
        let owner = if refusal == "running" {
            Some(StockQuiescence::acquire(data.path()).unwrap())
        } else {
            None
        };
        let backup = if refusal == "backup" {
            crate::storage::custody::backup_guard::Lease::open(&target.join(".custody"), true)
                .unwrap()
        } else {
            None
        };
        match refusal {
            "seed" => std::fs::write(
                data.path()
                    .join(format!("agentd/.native-node-{operation}/partial")),
                b"incomplete seed",
            )
            .unwrap(),
            "handoff" => std::fs::write(
                data.path().join("store/.native-cache-handoff-v1.json"),
                b"{}",
            )
            .unwrap(),
            "selection" => {
                std::fs::write(data.path().join("store/.native-profile-v1.json"), b"{}").unwrap()
            }
            "native-cache" => {
                std::fs::write(data.path().join("agentd/node/native-node-v1.json"), b"{}").unwrap()
            }
            "marker" => {
                std::fs::write(target.join(".native-preparation-pending"), b"unknown").unwrap()
            }
            "physical-file" => {
                std::fs::write(target.join(".custody/actors/unregistered"), b"").unwrap()
            }
            "symlink" => {
                let marker = data.path().join("outside-marker");
                std::fs::rename(target.join(".native-preparation-pending"), &marker).unwrap();
                std::os::unix::fs::symlink(marker, target.join(".native-preparation-pending"))
                    .unwrap();
            }
            _ => {}
        }
        assert!(
            NativePrimary::preserve_stock_preparation(data.path(), operation).is_err(),
            "must refuse {refusal}"
        );
        assert!(target.exists());
        assert!(data.path().join("agentd/node/original").exists());
        drop(backup);
        drop(owner);
    }
}

#[test]
fn preservation_never_overwrites_or_adopts_a_replaced_destination_or_target() {
    for replace in ["destination", "target", "seed", "original", "conflict"] {
        let (data, operation, target) = fixture();
        assert!(preserve(data.path(), operation, true).is_err());
        let destination = saved(data.path(), operation);
        let path = match replace {
            "destination" => destination.clone(),
            "target" => destination.join("target"),
            "seed" => data.path().join(format!("agentd/.native-node-{operation}")),
            "original" => data.path().join("agentd/node"),
            _ => target.clone(),
        };
        if replace == "conflict" {
            std::fs::create_dir(&path).unwrap();
        } else {
            let held = path.with_extension("held");
            std::fs::rename(&path, &held).unwrap();
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            if replace == "destination" {
                std::fs::copy(
                    held.join("preservation-v1.json"),
                    path.join("preservation-v1.json"),
                )
                .unwrap();
            }
        }
        assert!(
            NativePrimary::preserve_stock_preparation(data.path(), operation).is_err(),
            "must refuse replaced {replace}"
        );
    }
}

#[tokio::test]
async fn preservation_refuses_registered_streams_and_even_released_actor_census() {
    for registered in ["stream", "actor"] {
        let (data, operation, target) = fixture();
        let catalog = Catalog::open(&target.join(".custody"))
            .unwrap()
            .scoped(0, 0);
        if registered == "stream" {
            catalog.gate().unwrap().register_stream(&[1]).unwrap();
        } else {
            drop(catalog.actor(1).await.unwrap());
        }
        assert!(
            NativePrimary::preserve_stock_preparation(data.path(), operation).is_err(),
            "must refuse {registered}"
        );
        assert!(target.exists());
    }
}
