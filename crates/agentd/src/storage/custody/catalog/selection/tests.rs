use super::*;
use crate::storage::custody::{collector, publication, snapshot};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_resumes_on_both_sides_of_native_unlink_without_phantom_pins() {
    for unlinked in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let store =
            Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
        let path = root.path().join(".custody");
        let catalog = Catalog::create(&path).unwrap().scoped(0, 0);
        let local = tempfile::tempdir().unwrap();
        // The fixture is deliberately ref-free: this verifies the deletion
        // transaction boundary, not a made-up data reachability claim. The
        // real Raft/compaction lifecycle supplies the separate recovery proof.
        let state = crate::state::ShardState {
            last_applied: Some(openraft::LogId::new(
                openraft::CommittedLeaderId::new(1, 1),
                1,
            )),
            ..Default::default()
        };
        let mut copies = Vec::new();
        for _ in 0..4 {
            let captured = {
                let gate = catalog.gate().unwrap();
                let context = snapshot::prepare(&gate, 0, &state, 10, 10, 1024).unwrap();
                drop(gate);
                context
                    .write(
                        local.path(),
                        &crate::sm::Meta {
                            last_log_id: state.last_applied,
                            last_membership: state.membership.clone(),
                            snapshot_id: uuid::Uuid::new_v4().to_string(),
                        },
                    )
                    .unwrap()
            };
            copies.push(
                publication::snapshot(&catalog, &store, captured)
                    .await
                    .unwrap(),
            );
        }
        let oldest = &copies[0];
        let name = super::super::super::relative(&store, &oldest.key).unwrap();
        let gate = catalog.gate().unwrap();
        // Crash cuts immediately after the durable retirement decision, and
        // immediately after the fsynced native unlink, before descriptor erase.
        gate.db
            .execute("UPDATE bases SET live=2 WHERE name=?1", params![&name])
            .unwrap();
        if unlinked {
            let local = LocalObjects::open(&store).unwrap();
            let meta = store.inner.head(&oldest.key).await.unwrap();
            let stamp = local.candidate(&name, &meta).unwrap();
            assert!(local.unlink(&gate, &name, stamp).unwrap());
        }
        drop(gate);
        drop(catalog);
        let reopened = Catalog::open(&path).unwrap().scoped(0, 0);
        let now = crate::node::now_ms() + 9 * 86_400_000;
        let result = collector::bases(&reopened, &store, Duration::from_secs(7 * 86400), now)
            .await
            .unwrap();
        assert_eq!(result.snapshots, usize::from(!unlinked));
        assert!(!root.path().join(&name).exists());
        let remaining: i64 = reopened
            .gate()
            .unwrap()
            .db
            .query_row(
                "SELECT count(*) FROM bases WHERE name=?1",
                params![&name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            remaining, 0,
            "no unreachable descriptor or associated roots survive"
        );
        assert_eq!(store.snapshot_copies(0).await.unwrap().len(), 3);
        assert_eq!(
            collector::bases(&reopened, &store, Duration::from_secs(7 * 86400), now)
                .await
                .unwrap()
                .snapshots,
            0
        );
    }
}

mod pending;
