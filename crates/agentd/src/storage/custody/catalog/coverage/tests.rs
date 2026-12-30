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
