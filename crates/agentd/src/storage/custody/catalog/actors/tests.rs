use super::*;
use crate::storage::custody::{CustodyOwner, CustodyToken};

// Same test binary, one exact fixture; no ignored guard, external service or
// inherited provider workflow. Its owner FD lives until this child exits.
#[test]
fn actor_child_process_fixture() {
    let Some(directory) = std::env::var_os("EVERRUNS_CUSTODY_ACTOR_TEST_DIRECTORY") else {
        return;
    };
    let root = PathBuf::from(directory);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let catalog = Catalog::open(&root.join(".custody")).unwrap().scoped(0, 0);
    let _actor = runtime.block_on(catalog.actor(1)).unwrap();
    std::fs::write(root.join("actor-ready"), b"ready").unwrap();
    let mut byte = [0; 1];
    let _ = std::io::stdin().read(&mut byte);
}

struct ChildOwner(std::process::Child);
impl Drop for ChildOwner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killing_the_actual_owner_process_releases_liveness_but_not_queued_custody() {
    use std::process::{Command as Process, Stdio};
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let observer = catalog.actor(2).await.unwrap();
    let mut child = ChildOwner(
        Process::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::custody::catalog::actors::tests::actor_child_process_fixture",
                "--nocapture",
            ])
            .env("EVERRUNS_CUSTODY_ACTOR_TEST_DIRECTORY", root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !root.path().join("actor-ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "the controlled actor fixture exited before readiness"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut bytes = Vec::new();
    File::open(root.path().join(".custody/actors/0-1.lease"))
        .unwrap()
        .take((MAX_TOKEN + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap();
    let token = CustodyToken::decode(&bytes).unwrap();
    assert!(observer.observe_async(token).await.unwrap());
    assert!(catalog.actor(1).await.is_err());
    let intent = {
        let mut gate = catalog.gate().unwrap();
        let intent = gate
            .fixture_prepare([1; 32], ["packs/known".into()], 1, 1)
            .unwrap();
        gate.fixture_queued(&intent, 2).unwrap();
        intent
    };
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    assert!(!observer.observe_async(token).await.unwrap());
    let successor = catalog.actor(1).await.unwrap();
    assert!(observer.observe_async(successor.token()).await.unwrap());
    assert_ne!(successor.token(), token);
    assert_eq!(
        catalog.gate().unwrap().phase(intent.id).unwrap(),
        Some(Phase::Queued)
    );
    assert!(catalog.gate().unwrap().protected("packs/known").unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actor_proof_requires_the_real_live_owner_and_never_clears_a_durable_unknown() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(3, 1);
    let first: CustodyOwner = catalog.actor(1).await.unwrap();
    let second = catalog.actor(2).await.unwrap();
    let token: CustodyToken = second.token();
    assert_eq!(token.node_id(), 2);
    assert_eq!(
        CustodyToken::decode(token.encode().unwrap().as_bytes()).unwrap(),
        token
    );
    assert!(first.observe_async(token).await.unwrap());
    assert!(
        catalog.clone().scoped(3, 2).actor(2).await.is_err(),
        "a second incarnation cannot acquire the still-live same node slot"
    );
    let guard = catalog.gate().unwrap();
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            first.observe_async(token)
        )
        .await
        .unwrap()
        .unwrap(),
        "peer liveness must not wait behind catalogue/archive registration"
    );
    drop(guard);
    let retained = second.clone();
    drop(second);
    assert!(first.observe_async(token).await.unwrap());
    let intent = {
        let mut gate = catalog.gate().unwrap();
        let intent = gate
            .fixture_prepare([1; 32], ["packs/known".into()], 1, 1)
            .unwrap();
        gate.fixture_queued(&intent, 2).unwrap();
        intent
    };
    drop(retained);
    assert!(!first.observe_async(token).await.unwrap());
    assert!(catalog.gate().unwrap().protected("packs/known").unwrap());
    assert_eq!(
        catalog.gate().unwrap().phase(intent.id).unwrap(),
        Some(Phase::Queued)
    );
    let restarted = catalog.actor(2).await.unwrap();
    assert_ne!(restarted.token(), token);
    assert!(!first.observe_async(token).await.unwrap());
    assert!(first.observe_async(restarted.token()).await.unwrap());
}

#[tokio::test]
async fn copied_identity_and_self_reported_token_without_a_kernel_owner_are_not_peer_proof() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let source_catalog = Catalog::create(&source.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let source_actor = source_catalog.actor(2).await.unwrap();
    let original = source_actor.token();
    let metadata = destination.path().join(".custody");
    let old = Catalog::create(&metadata).unwrap();
    old.gate()
        .unwrap()
        .db
        .execute(
            "UPDATE metadata SET store=?1,epoch=?2",
            params![&original.logical.0, original.logical.1],
        )
        .unwrap();
    drop(old);
    let restored = Catalog::open(&metadata).unwrap().scoped(0, 0);
    let local = restored.actor(1).await.unwrap();
    let copied = metadata.join("actors").join(original.slot());
    std::fs::copy(
        source.path().join(".custody/actors").join(original.slot()),
        &copied,
    )
    .unwrap();
    assert!(
        !local.observe_async(original).await.unwrap(),
        "the same logical UUID is not a shared native domain"
    );
    let mut reported = original;
    reported.native = local.token().native;
    std::fs::write(&copied, reported.encode().unwrap()).unwrap();
    assert!(
        !local.observe_async(reported).await.unwrap(),
        "matching token bytes still do not prove a live exclusive owner"
    );
    let mut absent = reported;
    absent.node = 99;
    assert!(!local.observe_async(absent).await.unwrap());
    assert!(
        !metadata.join("actors").join(absent.slot()).exists(),
        "observation must not create peer slots"
    );
    let wire = reported.encode().unwrap();
    let unknown = format!("{},\"unknown\":true}}", wire.strip_suffix('}').unwrap());
    assert!(CustodyToken::decode(unknown.as_bytes()).is_err());
    assert!(CustodyToken::decode(&vec![b' '; MAX_TOKEN + 1]).is_err());
}

#[tokio::test]
async fn actor_slot_replacement_and_symlinks_cannot_preserve_live_ownership() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let actor = catalog.actor(1).await.unwrap();
    let observer = catalog.actor(2).await.unwrap();
    let token = actor.token();
    let named = root.path().join(".custody/actors").join(token.slot());
    let saved = outside.path().join("old-slot");
    std::fs::rename(&named, &saved).unwrap();
    std::fs::copy(&saved, &named).unwrap();
    assert!(actor.check_owned().is_err());
    assert!(!observer.observe_async(token).await.unwrap());
    let external = outside.path().join("preserve");
    std::fs::write(&external, b"preserve").unwrap();
    std::os::unix::fs::symlink(&external, root.path().join(".custody/actors/0-3.lease")).unwrap();
    assert!(catalog.actor(3).await.is_err());
    assert_eq!(std::fs::read(external).unwrap(), b"preserve");
}

#[tokio::test]
async fn guarded_wal_owner_cannot_silently_change_its_native_stream() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let actor = catalog.actor(1).await.unwrap();
    let token = actor.token();
    let owned = crate::storage::custody::AppendCustody::new(
        catalog.clone().with_actor(actor.clone()).unwrap(),
    );
    assert_eq!(owned.actor().unwrap().token(), token);
    assert!(
        catalog
            .clone()
            .scoped(0, 1)
            .with_actor(actor.clone())
            .is_err()
    );
    let bound = catalog.clone().with_actor(actor.clone()).unwrap();
    assert!(bound.clone().scoped(1, 0).gate().is_err());
    drop(actor);
    assert!(
        catalog.actor(1).await.is_err(),
        "WAL custody retains the actual owner lease"
    );
    drop(owned);
    drop(bound);
    assert_ne!(catalog.actor(1).await.unwrap().token(), token);
}
