//! Sparse archives must not let Raft discard the only unshipped prefix.
//! Exercise the actual WAL trait method, including cancellation and restart.
use super::{AppendCustody, catalog::Catalog, publication};
use crate::{store::Store, wal::Wal};
use openraft::{RaftLogReader, storage::RaftLogStorage};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_purge_waits_for_exact_continuous_primary_prefix_and_releases_io_while_waiting() {
    let local = tempfile::tempdir().unwrap();
    let primary = tempfile::tempdir().unwrap();
    let store = Store::open(
        url::Url::from_directory_path(primary.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let wal = Wal::open(local.path())
        .unwrap()
        .with_custody(AppendCustody::new(catalog.clone()));
    let entries: Vec<_> = (0..=20)
        .map(|index| crate::wal::tests::entry(1, index))
        .collect();
    crate::wal::tests::append_durable(&wal, entries.clone()).await;
    let through = entries[20].log_id;
    let mut writer = wal.clone();
    let mut cancelled = tokio::spawn(async move { writer.purge(through).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut cancelled)
            .await
            .is_err()
    );
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());
    assert_eq!(
        wal.clone().try_get_log_entries(0..=20).await.unwrap().len(),
        21,
        "cancelled/uncertain purge must not alter the log or purged metadata"
    );
    publication::log(&catalog, &store, 0, 0, entries[..5].to_vec())
        .await
        .unwrap();
    publication::log(&catalog, &store, 0, 0, entries[6..].to_vec())
        .await
        .unwrap();
    assert!(
        !catalog.gate().unwrap().durable_through(through).unwrap(),
        "a correct maximum and final LogId cannot conceal a missing middle entry"
    );
    let mut writer = wal.clone();
    let mut pending = tokio::spawn(async move { writer.purge(through).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut pending)
            .await
            .is_err()
    );
    crate::wal::tests::append_durable(&wal, vec![crate::wal::tests::entry(1, 21)]).await;
    assert_eq!(
        wal.clone()
            .try_get_log_entries(21..=21)
            .await
            .unwrap()
            .len(),
        1,
        "waiting for primary must hold neither the native I/O mutex nor its writer gate"
    );
    publication::log(&catalog, &store, 0, 0, entries[5..6].to_vec())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        wal.clone()
            .get_log_state()
            .await
            .unwrap()
            .last_purged_log_id,
        Some(through)
    );
    assert_eq!(wal.clone().try_get_log_entries(..).await.unwrap().len(), 1);
    drop(wal);
    let reopened = Wal::open(local.path())
        .unwrap()
        .with_custody(AppendCustody::new(
            Catalog::open(&primary.path().join(".custody"))
                .unwrap()
                .scoped(0, 0),
        ));
    assert_eq!(
        reopened
            .clone()
            .get_log_state()
            .await
            .unwrap()
            .last_purged_log_id,
        Some(through)
    );
    assert_eq!(
        reopened.clone().try_get_log_entries(..).await.unwrap()[0]
            .log_id
            .index,
        21
    );
    let wrong = openraft::LogId::new(openraft::CommittedLeaderId::new(2, 1), 20);
    assert!(
        !catalog.gate().unwrap().durable_through(wrong).unwrap(),
        "coverage is also bound to actual committed identity"
    );
}
