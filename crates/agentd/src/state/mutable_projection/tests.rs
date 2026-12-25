use super::*;
use crate::platform::Op;
use everruns_contracts::runtime::session_resource::{
    RegisterSessionResource, SessionResourceStatus,
};
use everruns_contracts::typed_id::EventId;
use serde_json::json;

fn state(active: u32) -> (ShardState, SessionId) {
    let id = SessionId::new();
    let mut shard = ShardState {
        active_protocol_version: active,
        ..Default::default()
    };
    shard.sessions.insert(
        id,
        SessionState {
            tenant: Some("org".into()),
            generation: 1,
            ..Default::default()
        },
    );
    (shard, id)
}
fn enable(shard: &mut ShardState, id: SessionId) -> Response {
    let state = &shard.sessions[&id];
    let command = Command::EnableMutableProjection {
        session: id,
        expected_generation: state.generation,
        expected_branch: state.branch,
        expected_revision: state.mutation_revision,
        now_ms: 100,
    };
    let response = shard.apply(command, &mut Vec::new());
    if matches!(&response, Response::Ok) {
        complete(shard, id);
    }
    response
}
fn complete(shard: &mut ShardState, id: SessionId) {
    let authority =
        crate::state::mutable_recovery::authority(&shard.sessions[&id], id, shard.incarnation)
            .unwrap();
    let request = EventId::new();
    for activate in [false, true] {
        assert!(matches!(
            shard.apply(
                Command::CompleteMutableRecovery {
                    step: crate::dp::MutableRecoveryStep {
                        authority: authority.clone(),
                        request,
                        activate
                    },
                    now_ms: 100
                },
                &mut Vec::new()
            ),
            Response::Ok
        ));
    }
}
fn resource(id: SessionId, key: &str, value: serde_json::Value) -> RecordOp {
    RecordOp::RegisterResource {
        entry: RegisterSessionResource {
            session_id: id,
            resource_id: key.into(),
            kind: "browser".into(),
            display_name: key.into(),
            status: SessionResourceStatus::Active,
            metadata: value,
        },
    }
}
fn change(shard: &mut ShardState, id: SessionId, op: RecordOp) -> Response {
    shard.apply(
        Command::Platform {
            session: id,
            action: Op::Records(op),
            now_ms: 100,
            seed: EventId::new(),
        },
        &mut Vec::new(),
    )
}
fn records(shard: &ShardState) -> Vec<Record> {
    shard
        .feed
        .records
        .iter()
        .map(|r| r.record.clone())
        .collect()
}

#[test]
fn old_protocol_keeps_optional_fields_absent_and_never_guesses_a_revision() {
    let (mut shard, id) = state(3);
    assert!(matches!(enable(&mut shard, id), Response::Rejected { .. }));
    change(&mut shard, id, resource(id, "a", json!({})));
    assert_eq!(shard.sessions[&id].mutation_revision, 0);
    assert!(!shard.sessions[&id].mutable_projection);
    let wire = serde_json::to_value(records(&shard)).unwrap();
    assert!(wire[0].get("stamp").is_none());
    assert!(
        serde_json::to_value(&shard.sessions[&id])
            .unwrap()
            .get("mutation_revision")
            .is_none()
    );
}
#[test]
fn enabling_establishes_a_complete_baseline_and_future_changes_share_the_copied_counter() {
    let (mut shard, id) = state(4);
    change(&mut shard, id, resource(id, "a", json!({"before":true})));
    assert!(matches!(enable(&mut shard, id), Response::Ok));
    let baseline = records(&shard);
    assert!(matches!(&baseline[1],Record::MutableReset {stamp,..} if stamp.revision==1));
    assert!(
        matches!(&baseline[2],Record::SessionResource {resource_id,stamp:Some(stamp),..} if resource_id=="a"&&stamp.revision==1)
    );
    change(
        &mut shard,
        id,
        RecordOp::DeregisterResource {
            resource_id: "a".into(),
        },
    );
    assert!(
        matches!(records(&shard).last(),Some(Record::SessionResource {resource,stamp:Some(stamp),..}) if resource.is_null()&&stamp.revision==2)
    );
    assert!(matches!(enable(&mut shard, id), Response::Duplicate));
    assert_eq!(shard.sessions[&id].mutation_revision, 2);
}
#[test]
fn overflow_and_oversized_first_progress_have_no_state_or_feed_prefix() {
    let (mut shard, id) = state(4);
    shard.sessions.get_mut(&id).unwrap().mutation_revision = u64::MAX;
    let before = serde_json::to_value(&shard.sessions[&id]).unwrap();
    assert!(matches!(enable(&mut shard, id), Response::Rejected { .. }));
    assert_eq!(before, serde_json::to_value(&shard.sessions[&id]).unwrap());
    assert!(records(&shard).is_empty());
    let (mut shard, id) = state(4);
    enable(&mut shard, id);
    let before = serde_json::to_value(&shard.sessions[&id]).unwrap();
    let feed = records(&shard);
    assert!(matches!(
        change(
            &mut shard,
            id,
            resource(
                id,
                "giant",
                json!({"data":"x".repeat(crate::dp::FEED_INGEST_MAX_BYTES)})
            )
        ),
        Response::Rejected { .. }
    ));
    assert_eq!(before, serde_json::to_value(&shard.sessions[&id]).unwrap());
    assert_eq!(
        serde_json::to_value(feed).unwrap(),
        serde_json::to_value(records(&shard)).unwrap()
    );
    shard.sessions.get_mut(&id).unwrap().mutation_revision = u64::MAX;
    assert!(matches!(
        change(&mut shard, id, resource(id, "new", json!({}))),
        Response::Rejected { .. }
    ));
    assert!(
        !shard.sessions[&id]
            .platform
            .records
            .resources
            .contains_key("new")
    );
}
#[test]
fn periodic_baselines_bound_tombstones_even_when_other_causal_users_advance_the_counter() {
    let (mut shard, id) = state(4);
    enable(&mut shard, id);
    shard.sessions.get_mut(&id).unwrap().mutation_revision = 999;
    change(&mut shard, id, resource(id, "current", json!({})));
    let resets = records(&shard)
        .into_iter()
        .filter(|r| matches!(r, Record::MutableReset { .. }))
        .count();
    assert_eq!(resets, 2);
    assert_eq!(shard.sessions[&id].mutable_baseline_revision, 1000);
}
#[test]
fn move_away_and_back_preserves_counter_across_lower_local_indices_and_rejects_rewinds() {
    let (mut a, id) = state(4);
    enable(&mut a, id);
    change(&mut a, id, resource(id, "a", json!({})));
    let mut image = a.sessions[&id].clone();
    image.generation = 2;
    a.sessions.get_mut(&id).unwrap().placement = Placement::Frozen;
    assert!(matches!(
        a.apply(
            Command::Forward {
                session: id,
                shard: 1,
                generation: 2
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    let mut b = ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    assert!(matches!(
        b.apply(
            Command::Import {
                session: id,
                image: Box::new(image)
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    b.apply(
        Command::Activate {
            session: id,
            generation: 2,
        },
        &mut Vec::new(),
    );
    change(&mut b, id, resource(id, "b", json!({})));
    let mut image = b.sessions[&id].clone();
    image.generation = 3;
    assert_eq!(image.mutation_revision, 3);
    assert!(matches!(
        a.apply(
            Command::Import {
                session: id,
                image: Box::new(image.clone())
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    a.apply(
        Command::Activate {
            session: id,
            generation: 3,
        },
        &mut Vec::new(),
    );
    change(&mut a, id, resource(id, "back", json!({})));
    assert_eq!(a.sessions[&id].mutation_revision, 4);
    image.generation = 4;
    image.mutation_revision = 1;
    assert!(matches!(
        a.apply(
            Command::Import {
                session: id,
                image: Box::new(image.clone())
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    image.mutation_revision = 100;
    image.mutable_projection = false;
    assert!(matches!(
        a.apply(
            Command::Import {
                session: id,
                image: Box::new(image)
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
}
#[test]
fn restore_max_bumps_counter_and_reconciles_the_full_new_history_without_reviving_old_keys() {
    let (mut shard, id) = state(4);
    enable(&mut shard, id);
    change(&mut shard, id, resource(id, "old-only", json!({})));
    let mut image = shard.sessions[&id].clone();
    image.platform.records.resources.clear();
    image.mutation_revision = 0;
    image.mutable_projection = false;
    let state = shard.sessions.get_mut(&id).unwrap();
    state.placement = Placement::Frozen;
    state.revert_pending = Some(99);
    let before = records(&shard).len();
    assert!(matches!(
        shard.apply(
            Command::Revert {
                session: id,
                image: Box::new(image),
                branch: 99,
                now_ms: 200
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    assert!(crate::state::mutable_recovery::blocked(
        &shard.sessions[&id]
    ));
    complete(&mut shard, id);
    let restored = &shard.sessions[&id];
    assert_eq!(
        (
            restored.mutation_revision,
            restored.mutable_projection,
            restored.mutable_baseline_revision
        ),
        (4, true, 4)
    );
    assert!(records(&shard)[before..].iter().any(|r|matches!(r,Record::MutableReset {stamp,..} if stamp.revision==4&&stamp.history_branch==99)));
    assert!(
        !records(&shard)[before..].iter().any(
            |r| matches!(r,Record::SessionResource {resource_id,..} if resource_id=="old-only")
        )
    );
}

fn exact_sizes(shard: &ShardState, id: SessionId) {
    let state = &shard.sessions[&id];
    let cached = state.mutable_catalog_size.unwrap();
    let measured = crate::state::mutable_catalog::full_size(state, id).unwrap();
    assert_eq!(
        (cached.catalog_bytes, cached.notice_bytes),
        (measured.catalog_bytes, measured.notice_bytes)
    );
    let stamp = stamp(state, state.mutation_revision);
    let predicted = crate::state::mutable_catalog::baseline_size(
        cached,
        state.platform.records.resources.len() + state.platform.records.leases.len(),
        id,
        stamp,
    )
    .unwrap();
    let wire = serde_json::to_vec(&snapshot(state, id, state.mutation_revision).unwrap()).unwrap();
    assert_eq!(
        predicted,
        wire.len(),
        "normalized stamp accounting must match exact full encoding"
    );
}
#[test]
fn incremental_catalog_sizes_match_full_encoding_with_escaping_deletes_and_lease_pairs() {
    let (mut shard, id) = state(4);
    enable(&mut shard, id);
    exact_sizes(&shard, id);
    for n in 1..24 {
        let key = format!("é-\"\\\n{}", n % 5);
        assert!(matches!(
            change(
                &mut shard,
                id,
                resource(id, &key, json!({"escaped":"é\"\\\n\u{0000}".repeat(n)}))
            ),
            Response::Value { .. }
        ));
        exact_sizes(&shard, id);
        if n % 3 == 0 {
            change(
                &mut shard,
                id,
                RecordOp::DeregisterResource { resource_id: key },
            );
            exact_sizes(&shard, id);
        }
    }
    let input=serde_json::from_value(json!({"session_id":id,"provider":"p","resource_type":"browser","external_id":"é-lease","display_name":"hello","owner_user_id":null,"connection_id":null,"lease_duration_seconds":900,"metadata":{"utf":"é\"\\\n"}})).unwrap();
    let key = everruns_contracts::typed_id::LeasedResourceId::new();
    assert!(matches!(
        change(&mut shard, id, RecordOp::UpsertLease { input, id: key }),
        Response::Value { .. }
    ));
    exact_sizes(&shard, id);
    change(
        &mut shard,
        id,
        RecordOp::ReleaseLease {
            provider: "p".into(),
            resource_type: "browser".into(),
            external_id: "é-lease".into(),
        },
    );
    exact_sizes(&shard, id);
}
#[test]
fn partial_staging_keeps_full_registry_quotas_and_preserves_unrelated_entries() {
    let (mut shard, id) = state(4);
    enable(&mut shard, id);
    for n in 0..crate::session_records::MAX_RESOURCES {
        assert!(matches!(
            change(&mut shard, id, resource(id, &format!("key{n}"), json!({}))),
            Response::Value { .. }
        ));
    }
    let revision = shard.sessions[&id].mutation_revision;
    assert!(matches!(
        change(&mut shard, id, resource(id, "too-many", json!({}))),
        Response::Rejected { .. }
    ));
    assert_eq!(shard.sessions[&id].mutation_revision, revision);
    assert_eq!(
        shard.sessions[&id].platform.records.resources.len(),
        crate::session_records::MAX_RESOURCES
    );
    assert!(matches!(
        change(
            &mut shard,
            id,
            resource(id, "key0", json!({"updated":true}))
        ),
        Response::Value { .. }
    ));
    assert!(
        shard.sessions[&id]
            .platform
            .records
            .resources
            .contains_key("key255")
    );
    exact_sizes(&shard, id);
}
