//! Real staged/linked files at the publication crash cuts. A pending image
//! must not block qualified retention forever, or pretend to be a live base.
use super::*;
use crate::{
    packs::{PackBuilder, PackId},
    state::{SessionState, ShardState},
};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};

async fn pack(store: &Store) -> crate::store::SegRef {
    let mut event = Event::new(
        SessionId::new(),
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut builder = PackBuilder::new(PackId::new(0, 0, 1));
    let segment = builder.add(&[event], 0).unwrap();
    store.put_pack(builder).await.unwrap();
    segment
}

fn capture(
    catalog: &Catalog,
    local: &std::path::Path,
    index: u64,
    segment: Option<crate::store::SegRef>,
) -> snapshot::Captured {
    let mut state = ShardState {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            index,
        )),
        clock_ms: index as i64,
        ..Default::default()
    };
    if let Some(segment) = segment {
        state.sessions.insert(
            SessionId::new(),
            SessionState {
                segments: vec![segment],
                generation: 1,
                ..Default::default()
            },
        );
    }
    let gate = catalog.gate().unwrap();
    let context = snapshot::prepare(&gate, 0, &state, 100, 10, 1024).unwrap();
    drop(gate);
    context
        .write(
            local,
            &crate::sm::Meta {
                last_log_id: state.last_applied,
                last_membership: state.membership.clone(),
                snapshot_id: uuid::Uuid::new_v4().to_string(),
            },
        )
        .unwrap()
}

async fn pending(
    catalog: &Catalog,
    store: &Store,
    captured: snapshot::Captured,
    linked: bool,
    sidecar: bool,
) -> String {
    let id = captured.meta.snapshot_id.clone();
    let index = captured.meta.last_log_id.unwrap().index;
    let staged = store
        .stage_compressed_snapshot(0, index, captured.clock_ms, &captured.file)
        .await
        .unwrap();
    let target = staged.target(store, 0, &id);
    let mut gate = catalog.gate().unwrap();
    let ticket = gate.stage_base(store, &target, &captured, 100).unwrap();
    if linked {
        store
            .publish_compressed_snapshot(0, &id, &ticket.packs, staged)
            .await
            .unwrap();
    } else if sidecar {
        store
            .put_pack_list(0, &target.key, &ticket.packs)
            .await
            .unwrap();
    }
    // Deliberately omit base_live, exactly as a failed/ambiguous publication.
    ticket.name
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn obsolete_pending_bases_reclaim_without_hiding_newer_uncertainty_or_blocking_recovery() {
    for (linked, sidecar, retiring) in [
        (false, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let store =
            Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
        let path = root.path().join(".custody");
        let catalog = Catalog::create(&path).unwrap().scoped(0, 0);
        let old = pack(&store).await;
        let future = pack(&store).await;
        let orphan = pack(&store).await;
        let old_name = pending(
            &catalog,
            &store,
            capture(&catalog, local.path(), 9, Some(old)),
            linked,
            sidecar,
        )
        .await;
        for index in [20, 30, 40, 50] {
            publication::snapshot(
                &catalog,
                &store,
                capture(&catalog, local.path(), index, None),
            )
            .await
            .unwrap();
        }
        let future_name = pending(
            &catalog,
            &store,
            capture(&catalog, local.path(), 100, Some(future)),
            true,
            true,
        )
        .await;
        if retiring {
            catalog
                .gate()
                .unwrap()
                .db
                .execute("UPDATE bases SET live=2 WHERE name=?1", params![&old_name])
                .unwrap();
        }
        drop(catalog);
        let reopened = Catalog::open(&path).unwrap().scoped(0, 0);
        let now = crate::node::now_ms() + 9 * 86_400_000;
        collector::bases(&reopened, &store, Duration::from_secs(7 * 86400), now)
            .await
            .unwrap();
        let gate = reopened.gate().unwrap();
        let obsolete: bool = gate
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1)",
                params![&old_name],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !obsolete,
            "obsolete pending publication must release its own exact closure"
        );
        assert!(
            !gate
                .protected(
                    &super::super::super::super::relative(
                        &store,
                        &store.pack_key(old.pack.unwrap())
                    )
                    .unwrap()
                )
                .unwrap()
        );
        assert!(
            gate.protected(
                &super::super::super::super::relative(
                    &store,
                    &store.pack_key(future.pack.unwrap())
                )
                .unwrap()
            )
            .unwrap()
        );
        let phase: i64 = gate
            .db
            .query_row(
                "SELECT live FROM bases WHERE name=?1",
                params![&future_name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            phase, 0,
            "a newer unresolved publication is never inferred obsolete"
        );
        drop(gate);
        assert!(store.inner.head(&store.key(&old_name)).await.is_err());
        assert!(
            store
                .inner
                .head(&store.pack_refs_key(0, &store.key(&old_name)))
                .await
                .is_err()
        );
        assert!(
            store
                .inner
                .head(&store.pack_refs_key(0, &store.key(&future_name)))
                .await
                .is_ok()
        );
        let swept = collector::packs(&reopened, &store, Duration::from_secs(7 * 86400), now)
            .await
            .unwrap();
        assert_eq!(swept.deleted, 2);
        assert!(
            store
                .inner
                .head(&store.pack_key(old.pack.unwrap()))
                .await
                .is_err()
        );
        assert!(
            store
                .inner
                .head(&store.pack_key(orphan.pack.unwrap()))
                .await
                .is_err()
        );
        assert!(
            store
                .inner
                .head(&store.pack_key(future.pack.unwrap()))
                .await
                .is_ok()
        );
        let selected = super::super::super::super::backend::guarded(&store, &reopened).unwrap();
        let restored = crate::restore::state_at_known_tip(
            &selected,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: 50,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.last, 50);
        assert!(restored.state.sessions.is_empty());
    }
}
