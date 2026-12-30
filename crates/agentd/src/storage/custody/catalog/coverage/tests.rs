use super::*;
use crate::storage::custody::publication;

#[tokio::test]
async fn disjoint_live_ranges_are_not_a_contiguous_shipment_resume_receipt() {
    let root = tempfile::tempdir().unwrap();
    let store =
        crate::store::Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str())
            .unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    // Ref-free immutable source fixtures isolate interval selection. Actual
    // applied-prefix provenance is covered by the real Raft+Shipper fixture.
    let entries = |first, last| {
        (first..=last)
            .map(|index| crate::types::Entry {
                log_id: LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
                payload: openraft::EntryPayload::Normal(crate::state::Command::FeedAcked {
                    through: (index, 0),
                }),
            })
            .collect()
    };
    publication::log(&catalog, &store, 0, 0, entries(5, 5))
        .await
        .unwrap();
    assert_eq!(catalog.gate().unwrap().primary_tip().unwrap(), None);
    publication::log(&catalog, &store, 0, 0, entries(0, 1))
        .await
        .unwrap();
    assert_eq!(catalog.gate().unwrap().primary_tip().unwrap(), Some(1));
    publication::log(&catalog, &store, 0, 0, entries(3, 4))
        .await
        .unwrap();
    assert_eq!(catalog.gate().unwrap().primary_tip().unwrap(), Some(1));
    publication::log(&catalog, &store, 0, 0, entries(2, 2))
        .await
        .unwrap();
    assert_eq!(catalog.gate().unwrap().primary_tip().unwrap(), Some(5));
    assert_eq!(
        catalog.scoped(1, 0).gate().unwrap().primary_tip().unwrap(),
        None
    );
}

#[tokio::test]
async fn coupled_base_cannot_greenwash_missing_wal_for_sparse_transition() {
    use crate::storage::custody::snapshot;
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let store =
        crate::store::Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str())
            .unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let entry = |index| crate::types::Entry {
        log_id: LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Blank,
    };
    for index in [1, 5] {
        let state = crate::state::ShardState {
            last_applied: Some(entry(index).log_id),
            ..Default::default()
        };
        let captured = {
            let gate = catalog.gate().unwrap();
            snapshot::prepare(&gate, 0, &state, 10, 10, 1024)
                .unwrap()
                .write(
                    local.path(),
                    &crate::sm::Meta {
                        last_log_id: state.last_applied,
                        last_membership: state.membership.clone(),
                        snapshot_id: Uuid::new_v4().to_string(),
                    },
                )
                .unwrap()
        };
        publication::snapshot(&catalog, &store, captured)
            .await
            .unwrap();
    }
    publication::log(&catalog, &store, 0, 0, vec![entry(5)])
        .await
        .unwrap();
    assert_eq!(
        catalog.gate().unwrap().primary_tip().unwrap(),
        Some(5),
        "a full base alone can recover latest state"
    );
    assert!(
        catalog.gate().unwrap().qualify_sparse_history().is_err(),
        "latest-only proof must not authorize sparse history"
    );
    assert!(
        !catalog
            .gate()
            .unwrap()
            .sparse_archive_prefix(entry(5).log_id)
            .unwrap()
    );
    publication::log(&catalog, &store, 0, 0, (2..=4).map(entry).collect())
        .await
        .unwrap();
    catalog.gate().unwrap().qualify_sparse_history().unwrap();
    assert!(
        catalog
            .gate()
            .unwrap()
            .sparse_archive_prefix(entry(5).log_id)
            .unwrap()
    );
    assert!(
        !catalog
            .gate()
            .unwrap()
            .sparse_archive_prefix(LogId::new(openraft::CommittedLeaderId::new(2, 1), 5))
            .unwrap(),
        "index alone is not assigned log identity"
    );
}
