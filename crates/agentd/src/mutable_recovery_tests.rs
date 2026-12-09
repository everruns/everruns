use super::*;
use crate::dp::MutableRecoveryStep;
use crate::state::Command;
fn session() -> (ShardState, SessionId) {
    let id = SessionId::new();
    let mut state = ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    state.sessions.insert(
        id,
        SessionState {
            tenant: Some("org".into()),
            generation: 1,
            ..Default::default()
        },
    );
    suspend(state.sessions.get_mut(&id).unwrap(), false);
    (state, id)
}
fn step(
    state: &ShardState,
    id: SessionId,
    request: EventId,
    activate: bool,
) -> MutableRecoveryStep {
    MutableRecoveryStep {
        authority: authority(&state.sessions[&id], id, state.incarnation).unwrap(),
        request,
        activate,
    }
}
fn apply(state: &mut ShardState, step: MutableRecoveryStep) -> Response {
    state.apply(
        Command::CompleteMutableRecovery { step, now_ms: 1 },
        &mut Vec::new(),
    )
}
#[test]
fn proof_and_activation_lost_replies_are_idempotent() {
    let (mut state, id) = session();
    let request = EventId::new();
    let proof = step(&state, id, request, false);
    assert!(matches!(apply(&mut state, proof.clone()), Response::Ok));
    assert!(matches!(
        apply(&mut state, proof.clone()),
        Response::Duplicate
    ));
    assert!(blocked(&state.sessions[&id]));
    assert!(state.feed.records.is_empty());
    let active = MutableRecoveryStep {
        activate: true,
        ..proof
    };
    assert!(matches!(apply(&mut state, active.clone()), Response::Ok));
    let revision = state.sessions[&id].mutation_revision;
    let count = state.feed.records.len();
    assert!(matches!(&state.feed.records.back().unwrap().record,
        crate::dp::Record::Session{history_branch:Some(branch),projection_only:true,..} if *branch==state.sessions[&id].branch));
    assert!(matches!(apply(&mut state, active), Response::Duplicate));
    assert_eq!(state.sessions[&id].mutation_revision, revision);
    assert_eq!(state.feed.records.len(), count);
}
#[test]
fn a_concurrent_restore_invalidates_an_old_probe_even_at_a_larger_revision() {
    let (mut state, id) = session();
    state.sessions.get_mut(&id).unwrap().mutation_revision = 900;
    let old = step(&state, id, EventId::new(), false);
    let restored = state.sessions.get_mut(&id).unwrap();
    restored.branch = 77;
    restored.mutation_revision = 1;
    suspend(restored, false);
    assert!(matches!(apply(&mut state, old), Response::Rejected { .. }));
    assert_eq!(state.sessions[&id].branch, 77);
    assert!(blocked(&state.sessions[&id]));
}
#[test]
fn a_move_after_proof_refuses_activation_on_the_changed_generation() {
    let (mut state, id) = session();
    let proof = step(&state, id, EventId::new(), false);
    assert!(matches!(apply(&mut state, proof.clone()), Response::Ok));
    state.sessions.get_mut(&id).unwrap().generation = 2;
    assert!(matches!(
        apply(
            &mut state,
            MutableRecoveryStep {
                activate: true,
                ..proof
            }
        ),
        Response::Rejected { .. }
    ));
    assert!(blocked(&state.sessions[&id]));
}
#[test]
fn replaced_proof_request_cannot_activate_or_replay_a_later_request() {
    let (mut state, id) = session();
    let first = step(&state, id, EventId::new(), false);
    assert!(matches!(apply(&mut state, first.clone()), Response::Ok));
    let second = step(&state, id, EventId::new(), false);
    assert!(matches!(apply(&mut state, second.clone()), Response::Ok));
    assert!(matches!(
        apply(
            &mut state,
            MutableRecoveryStep {
                activate: true,
                ..first
            }
        ),
        Response::Rejected { .. }
    ));
    assert!(matches!(
        apply(
            &mut state,
            MutableRecoveryStep {
                activate: true,
                ..second
            }
        ),
        Response::Ok
    ));
}
#[test]
fn old_decoders_retain_the_recovery_fence_in_existing_fields_until_ratchet() {
    let (mut state, id) = session();
    state.active_protocol_version = 3;
    suspend(state.sessions.get_mut(&id).unwrap(), true);
    let stored = serde_json::to_value(&state.sessions[&id]).unwrap();
    assert_eq!(stored["placement"], "frozen");
    assert!(stored["authority"]["records"].get(KEY).is_some());
    let proof = step(&state, id, EventId::new(), false);
    assert!(matches!(
        apply(&mut state, proof),
        Response::Rejected { .. }
    ));
    state.active_protocol_version = 4;
    let proof = step(&state, id, EventId::new(), false);
    assert!(matches!(apply(&mut state, proof.clone()), Response::Ok));
    assert!(matches!(
        apply(
            &mut state,
            MutableRecoveryStep {
                activate: true,
                ..proof
            }
        ),
        Response::Ok
    ));
    assert_eq!(state.sessions[&id].placement, Placement::Live);
}
#[test]
fn unknown_recovered_branch_cannot_emit_mutable_records_before_proof() {
    let (mut state, id) = session();
    state.sessions.get_mut(&id).unwrap().mutable_projection = true;
    let response = state.apply(
        Command::Platform {
            session: id,
            action: crate::platform::Op::Records(
                crate::session_records::RecordOp::ResourceStatus {
                    resource_id: "missing".into(),
                    status:everruns_contracts::runtime::session_resource::SessionResourceStatus::Active,
                },
            ),
            now_ms: 1,
            seed: EventId::new(),
        },
        &mut Vec::new(),
    );
    assert!(matches!(response, Response::Rejected { .. }));
    assert!(state.feed.records.is_empty());
}

#[test]
fn pending_cleanup_is_local_and_does_not_publish_an_unauthorized_projection() {
    let (mut state, id) = session();
    state.sessions.get_mut(&id).unwrap().mutable_projection = true;
    let response = state.apply(
        Command::Platform {
            session: id,
            action: crate::platform::Op::Records(
                crate::session_records::RecordOp::DeregisterResource {
                    resource_id: "missing".into(),
                },
            ),
            now_ms: 1,
            seed: EventId::new(),
        },
        &mut Vec::new(),
    );
    assert!(!matches!(response, Response::Rejected { .. }));
    assert!(blocked(&state.sessions[&id]));
    assert!(state.feed.records.is_empty());
}

#[test]
fn cp_initiated_first_proof_keeps_oversized_legacy_catalog_cleanup_available() {
    use everruns_contracts::runtime::session_resource::{
        SessionResourceEntry, SessionResourceStatus,
    };
    let (mut state, id) = session();
    let session = state.sessions.get_mut(&id).unwrap();
    session.authority.records.remove(KEY);
    let now = chrono::Utc::now();
    session.platform.records.resources.insert(
        "oversized".into(),
        SessionResourceEntry {
            session_id: id,
            resource_id: "oversized".into(),
            kind: "browser".into(),
            display_name: "large".into(),
            status: SessionResourceStatus::Active,
            metadata: serde_json::json!({"payload":"x".repeat(4<<20)}),
            created_at: now,
            updated_at: now,
        },
    );
    let proof = step(&state, id, EventId::new(), false);
    assert!(matches!(
        apply(&mut state, proof),
        Response::Rejected { .. }
    ));
    assert!(!blocked(&state.sessions[&id]));
    assert!(!state.sessions[&id].mutable_projection);
    assert!(!matches!(
        state.apply(
            Command::Platform {
                session: id,
                action: crate::platform::Op::Records(
                    crate::session_records::RecordOp::DeregisterResource {
                        resource_id: "oversized".into()
                    }
                ),
                now_ms: 1,
                seed: EventId::new()
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    assert!(state.sessions[&id].platform.records.resources.is_empty());
}

#[test]
fn a_recovered_branch_can_move_back_without_comparing_an_old_branch_revision_floor() {
    let (mut state, id) = session();
    let old = state.sessions.get_mut(&id).unwrap();
    old.branch = 0;
    old.mutation_revision = 900;
    old.mutable_projection = true;
    old.placement = Placement::Frozen;
    old.moving_to = Some(1);
    assert!(matches!(
        state.apply(
            Command::Forward {
                session: id,
                shard: 1,
                generation: 2
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    assert_eq!(state.forwarded[&id].history_branch, Some(0));
    let mut image = SessionState {
        tenant: Some("org".into()),
        generation: 3,
        branch: 77,
        mutation_revision: 1,
        mutable_projection: true,
        ..Default::default()
    };
    suspend(&mut image, false);
    let mut same_branch = image.clone();
    same_branch.branch = 0;
    suspend(&mut same_branch, false);
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(same_branch)
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    let mut stale_placement = image.clone();
    stale_placement.generation = 1;
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(stale_placement)
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    let mut unfenced_epoch = image.clone();
    unfenced_epoch.authority.records.remove(KEY);
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(unfenced_epoch)
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    // A legacy tombstone without a branch cannot discard its revision floor.
    state.forwarded.get_mut(&id).unwrap().history_branch = None;
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(image.clone())
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    state.forwarded.get_mut(&id).unwrap().history_branch = Some(0);
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(image)
            },
            &mut Vec::new()
        ),
        Response::Ok
    ));
    assert_eq!(state.sessions[&id].mutation_revision, 1);
    assert_eq!(state.sessions[&id].branch, 77);
    assert!(blocked(&state.sessions[&id]));
}

#[test]
fn protocol_four_bootstrap_fences_only_projection_and_preserves_turn_admission() {
    let (mut state, id) = session();
    state.active_protocol_version = 3;
    state
        .sessions
        .get_mut(&id)
        .unwrap()
        .authority
        .records
        .remove(KEY);
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 4,
                members: Vec::new()
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert!(blocked(&state.sessions[&id]));
    assert_eq!(state.sessions[&id].placement, Placement::Live);
    assert!(matches!(
        state.apply(
            Command::Claim {
                injected_runtime: false,
                session: id,
                holder: "engine".into(),
                node: 1,
                ttl_ms: 1000,
                now_ms: 1,
                claim_id: None
            },
            &mut changes
        ),
        Response::Value { .. }
    ));
    assert!(
        state
            .schedule_inventory
            .mutable_pending_page(None)
            .contains(&id)
    );
    assert!(
        state.feed.records.is_empty(),
        "ratchet emits no baseline JSON or outcome"
    );
    let proof = step(&state, id, EventId::new(), false);
    assert!(matches!(apply(&mut state, proof.clone()), Response::Ok));
    assert!(matches!(
        apply(
            &mut state,
            MutableRecoveryStep {
                activate: true,
                ..proof
            }
        ),
        Response::Ok
    ));
    assert!(!blocked(&state.sessions[&id]));
    assert!(matches!(
        &state.feed.records.back().unwrap().record,
        crate::dp::Record::Session {
            projection_only: true,
            ..
        }
    ));
}
