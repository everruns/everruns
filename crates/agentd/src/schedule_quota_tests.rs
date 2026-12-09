//! Admission proofs exercise the actual reducers, with distinct shard states.
use super::*;
use crate::platform::{Op, ScheduleChange};
use crate::state::SessionState;
use std::sync::{Arc, Barrier, Mutex};
const NOW: i64 = 1_800_000_000_000;
fn apply(state: &mut ShardState, command: Command) -> Response {
    state.apply(command, &mut Vec::new())
}
fn directory(limit: u64) -> ShardState {
    let mut state = ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    state.shards.insert(0, [(1, "a".into())].into());
    state.shards.insert(1, [(2, "b".into())].into());
    let config = state.orgs.orgs.entry("org".into()).or_default();
    config.policy.limits = serde_json::json!({"max_session_schedules_per_org":limit});
    config.schedule_quota = Some(Ledger {
        permits: BTreeMap::new(),
        revision: 1,
    });
    state
}
fn session(id: SessionId) -> ShardState {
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
    state.schedule_inventory.rebuild(&state.sessions);
    state
}
fn schedule(id: SessionId) -> everruns_contracts::runtime::session_schedule::SessionSchedule {
    crate::platform_store::build(
        id,
        "later".into(),
        None,
        Some(chrono::DateTime::from_timestamp_millis(NOW + 86_400_000).unwrap()),
        "UTC".into(),
        chrono::DateTime::from_timestamp_millis(NOW).unwrap(),
    )
    .unwrap()
}
fn permit(state: &ShardState, id: SessionId, schedule: ScheduleId) -> Permit {
    Permit {
        org: "org".into(),
        session: id,
        schedule,
        request: EventId::new(),
        context: Context::of(&state.sessions[&id], state.incarnation),
        reserved_at_ms: 0,
        bootstrap: false,
    }
}
fn reserve(state: &mut ShardState, permit: Permit) -> Response {
    apply(
        state,
        Command::ScheduleQuota {
            org: "org".into(),
            operation: DirectoryOp::Reserve { permit },
            now_ms: NOW,
        },
    )
}
fn taken(response: Response) -> Permit {
    let Response::Value { value } = response else {
        panic!("{response:?}")
    };
    serde_json::from_value(value).unwrap()
}
fn admit(
    state: &mut ShardState,
    permit: Permit,
    schedule: everruns_contracts::runtime::session_schedule::SessionSchedule,
) -> Response {
    apply(
        state,
        Command::ScheduleAdmission {
            session: permit.session,
            permit,
            action: Op::CreateSchedule {
                schedule: Box::new(schedule),
            },
            now_ms: NOW,
            seed: EventId::new(),
        },
    )
}

#[test]
fn simultaneous_distinct_session_shards_cannot_both_reserve_the_final_slot() {
    let a = SessionId::new();
    let b = SessionId::new();
    let mut shard_a = session(a);
    let mut shard_b = session(b);
    let schedule_a = schedule(a);
    let schedule_b = schedule(b);
    let requests = [
        permit(&shard_a, a, schedule_a.id),
        permit(&shard_b, b, schedule_b.id),
    ];
    let directory = Arc::new(Mutex::new(directory(1)));
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = requests
        .into_iter()
        .map(|request| {
            let directory = directory.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                reserve(&mut directory.lock().unwrap(), request)
            })
        })
        .collect();
    barrier.wait();
    let responses: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        responses
            .iter()
            .filter(|r| matches!(r, Response::Value { .. }))
            .count(),
        1
    );
    for (index, response) in responses.into_iter().enumerate() {
        if let Response::Value { value } = response {
            let permit = serde_json::from_value(value).unwrap();
            assert!(matches!(
                if index == 0 {
                    admit(&mut shard_a, permit, schedule_a.clone())
                } else {
                    admit(&mut shard_b, permit, schedule_b.clone())
                },
                Response::Value { .. }
            ));
        }
    }
    let active = shard_a.sessions[&a].platform.active() + shard_b.sessions[&b].platform.active();
    assert_eq!(active, 1);
    assert_eq!(
        directory.lock().unwrap().orgs.orgs["org"]
            .schedule_quota
            .as_ref()
            .unwrap()
            .permits
            .len(),
        1
    );
}

#[test]
fn an_uncertain_write_needs_a_committed_fence_before_its_slot_can_be_reused() {
    let id = SessionId::new();
    let other = SessionId::new();
    let mut shard = session(id);
    let mut directory = directory(1);
    let planned = schedule(id);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    let no_fence = Command::ScheduleQuota {
        org: "org".into(),
        operation: DirectoryOp::Release {
            permit: held.clone(),
            fence: None,
            deleted: false,
        },
        now_ms: NOW,
    };
    assert!(matches!(
        apply(&mut directory, no_fence),
        Response::Rejected { .. }
    ));
    assert!(matches!(
        reserve(
            &mut directory,
            permit(&session(other), other, schedule(other).id)
        ),
        Response::Rejected { .. }
    ));
    let Response::Value { value } = apply(
        &mut shard,
        Command::ScheduleFence {
            session: id,
            expected: held.context,
        },
    ) else {
        panic!("fence")
    };
    let fence = serde_json::from_value(value).unwrap();
    assert!(matches!(
        apply(
            &mut directory,
            Command::ScheduleQuota {
                org: "org".into(),
                operation: DirectoryOp::Release {
                    permit: held.clone(),
                    fence: Some(fence),
                    deleted: false
                },
                now_ms: NOW
            }
        ),
        Response::Ok
    ));
    assert!(matches!(
        reserve(
            &mut directory,
            permit(&session(other), other, schedule(other).id)
        ),
        Response::Value { .. }
    ));
    assert!(matches!(
        admit(&mut shard, held, planned),
        Response::Rejected { .. }
    ));
    assert_eq!(shard.sessions[&id].platform.active(), 0);
}

#[test]
fn lost_reserve_replies_keep_one_slot_and_cannot_replace_a_newer_token() {
    let id = SessionId::new();
    let shard = session(id);
    let mut directory = directory(1);
    let request = permit(&shard, id, schedule(id).id);
    let held = taken(reserve(&mut directory, request.clone()));
    assert_eq!(taken(reserve(&mut directory, request)), held);
    let mut changed = held.clone();
    changed.context.revision += 1;
    assert!(matches!(
        reserve(&mut directory, changed),
        Response::Rejected { .. }
    ));
    assert_eq!(
        directory.orgs.orgs["org"]
            .schedule_quota
            .as_ref()
            .unwrap()
            .permits
            .len(),
        1
    );
}

#[test]
fn legacy_over_cap_bootstrap_refuses_without_capping_the_report_and_cancellation_still_works() {
    let id = SessionId::new();
    let mut shard = session(id);
    shard.active_protocol_version = 3;
    let one = schedule(id);
    let two = schedule(id);
    for schedule in [one.clone(), two.clone()] {
        assert!(matches!(
            apply(
                &mut shard,
                Command::Platform {
                    session: id,
                    action: Op::CreateSchedule {
                        schedule: Box::new(schedule)
                    },
                    now_ms: NOW,
                    seed: EventId::new()
                }
            ),
            Response::Value { .. }
        ));
    }
    shard.active_protocol_version = 4;
    let mut directory = directory(1);
    directory.orgs.orgs.get_mut("org").unwrap().schedule_quota = None;
    let existing = vec![permit(&shard, id, one.id), permit(&shard, id, two.id)];
    assert!(matches!(
        apply(
            &mut directory,
            Command::ScheduleQuota {
                org: "org".into(),
                operation: DirectoryOp::Bootstrap {
                    registry: RegistryToken {
                        incarnation: 1,
                        revision: 0
                    },
                    shards: vec![0, 1],
                    config_revision: 0,
                    existing
                },
                now_ms: NOW
            }
        ),
        Response::Rejected { .. }
    ));
    assert!(directory.orgs.orgs["org"].schedule_quota.is_none());
    let before = shard.sessions[&id].mutation_revision;
    assert!(matches!(
        apply(
            &mut shard,
            Command::Platform {
                session: id,
                action: Op::UpdateSchedule {
                    id: one.id,
                    change: ScheduleChange {
                        enabled: Some(false),
                        ..Default::default()
                    }
                },
                now_ms: NOW,
                seed: EventId::new()
            }
        ),
        Response::Value { .. }
    ));
    assert_eq!(shard.sessions[&id].platform.active(), 1);
    assert!(shard.sessions[&id].mutation_revision > before);
}

#[test]
fn move_copy_inventory_deduplicates_identity_and_release_waits_out_frozen_sources() {
    let id = SessionId::new();
    let mut source = session(id);
    let schedule = schedule(id);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&source, id, schedule.id)));
    assert!(matches!(
        admit(&mut source, held.clone(), schedule),
        Response::Value { .. }
    ));
    assert!(matches!(
        apply(
            &mut source,
            Command::Freeze {
                session: id,
                to: Some(1)
            }
        ),
        Response::Ok
    ));
    let context = Context::of(&source.sessions[&id], source.incarnation);
    assert!(matches!(
        apply(
            &mut source,
            Command::ScheduleFence {
                session: id,
                expected: context
            }
        ),
        Response::Frozen
    ));
    let mut image = crate::sm::move_image(&source.sessions[&id]);
    image.generation = 2;
    let mut target = ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    assert!(matches!(
        apply(
            &mut target,
            Command::Import {
                session: id,
                image: Box::new(image)
            }
        ),
        Response::Ok
    ));
    let a = source.schedule_inventory.page("org", None).0;
    let b = target.schedule_inventory.page("org", None).0;
    let identities: std::collections::BTreeSet<_> = a
        .into_iter()
        .chain(b)
        .map(|r| key(r.session, r.schedule))
        .collect();
    assert_eq!(identities.len(), 1);
    assert!(matches!(
        apply(
            &mut target,
            Command::Activate {
                session: id,
                generation: 2
            }
        ),
        Response::Ok
    ));
    let mut restored: ShardState =
        serde_json::from_slice(&serde_json::to_vec(&target).unwrap()).unwrap();
    restored.resolve_definitions();
    assert_eq!(restored.schedule_inventory.page("org", None).0.len(), 1);
    // Old source generation proof cannot reactivate anything on the destination.
    let schedule_id = restored.sessions[&id]
        .platform
        .schedules
        .values()
        .next()
        .unwrap()
        .id;
    assert!(matches!(
        apply(
            &mut restored,
            Command::ScheduleAdmission {
                session: id,
                permit: held,
                action: Op::UpdateSchedule {
                    id: schedule_id,
                    change: ScheduleChange {
                        enabled: Some(true),
                        ..Default::default()
                    }
                },
                now_ms: NOW,
                seed: EventId::new()
            }
        ),
        Response::Rejected { .. }
    ));
}

#[test]
fn bootstrap_registry_aba_and_cap_updates_cannot_commit_a_stale_inventory() {
    let mut directory = directory(1);
    directory.orgs.orgs.get_mut("org").unwrap().schedule_quota = None;
    let old = RegistryToken {
        incarnation: 1,
        revision: directory.registry_revision,
    };
    assert!(matches!(
        apply(
            &mut directory,
            Command::RegisterQuotaShard {
                shard: 1,
                members: vec![(2, "changed".into())],
                active_protocol: 4,
                empty_metered_schedules: true
            }
        ),
        Response::Ok
    ));
    assert!(matches!(
        apply(
            &mut directory,
            Command::RegisterQuotaShard {
                shard: 1,
                members: vec![(2, "b".into())],
                active_protocol: 4,
                empty_metered_schedules: true
            }
        ),
        Response::Ok
    ));
    assert!(matches!(
        apply(
            &mut directory,
            Command::ScheduleQuota {
                org: "org".into(),
                operation: DirectoryOp::Bootstrap {
                    registry: old,
                    shards: vec![0, 1],
                    config_revision: 0,
                    existing: Vec::new()
                },
                now_ms: NOW
            }
        ),
        Response::Rejected { .. }
    ));
}

#[test]
fn cancelling_an_inactive_schedule_fences_an_earlier_pending_enable_in_the_same_entry() {
    let id = SessionId::new();
    let mut shard = session(id);
    shard.active_protocol_version = 3;
    let mut planned = schedule(id);
    planned.enabled = false;
    assert!(matches!(
        apply(
            &mut shard,
            Command::Platform {
                session: id,
                action: Op::CreateSchedule {
                    schedule: Box::new(planned.clone())
                },
                now_ms: NOW,
                seed: EventId::new()
            }
        ),
        Response::Value { .. }
    ));
    shard.active_protocol_version = 4;
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    let response = apply(
        &mut shard,
        Command::Batch {
            commands: vec![
                Command::Platform {
                    session: id,
                    action: Op::UpdateSchedule {
                        id: planned.id,
                        change: ScheduleChange {
                            enabled: Some(false),
                            ..Default::default()
                        },
                    },
                    now_ms: NOW,
                    seed: EventId::new(),
                },
                Command::ScheduleAdmission {
                    session: id,
                    permit: held,
                    action: Op::UpdateSchedule {
                        id: planned.id,
                        change: ScheduleChange {
                            enabled: Some(true),
                            ..Default::default()
                        },
                    },
                    now_ms: NOW,
                    seed: EventId::new(),
                },
            ],
        },
    );
    let Response::Batch { responses } = response else {
        panic!("expected batch")
    };
    assert!(matches!(responses[0], Response::Value { .. }));
    assert!(matches!(responses[1], Response::Rejected { .. }));
    assert_eq!(shard.sessions[&id].platform.active(), 0);
}

#[test]
fn a_completed_one_shot_releases_capacity_only_after_its_old_admission_is_fenced() {
    let id = SessionId::new();
    let mut shard = session(id);
    let planned = schedule(id);
    let schedule_id = planned.id;
    let due = planned.next_trigger_at.unwrap().timestamp_millis();
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, schedule_id)));
    assert!(matches!(
        admit(&mut shard, held.clone(), planned),
        Response::Value { .. }
    ));
    let before = shard.sessions[&id].mutation_revision;
    apply(
        &mut shard,
        Command::Platform {
            session: id,
            action: Op::FireSchedule {
                id: schedule_id,
                due_ms: due,
            },
            now_ms: due,
            seed: EventId::new(),
        },
    );
    assert_eq!(shard.sessions[&id].platform.active(), 0);
    assert!(shard.sessions[&id].mutation_revision > before);
    assert!(shard.schedule_inventory.page("org", None).0.is_empty());
    let expected = Context::of(&shard.sessions[&id], shard.incarnation);
    let Response::Value { value } = apply(
        &mut shard,
        Command::ScheduleFence {
            session: id,
            expected,
        },
    ) else {
        panic!("fence")
    };
    assert!(matches!(
        apply(
            &mut directory,
            Command::ScheduleQuota {
                org: "org".into(),
                operation: DirectoryOp::Release {
                    permit: held,
                    fence: Some(serde_json::from_value(value).unwrap()),
                    deleted: false
                },
                now_ms: due
            }
        ),
        Response::Ok
    ));
    assert!(
        directory.orgs.orgs["org"]
            .schedule_quota
            .as_ref()
            .unwrap()
            .permits
            .is_empty()
    );
}

#[test]
fn active_restore_additions_need_exact_capacity_and_old_protocol_bytes_stay_legacy() {
    let id = SessionId::new();
    let mut shard = session(id);
    let mut image = shard.sessions[&id].clone();
    let planned = schedule(id);
    image
        .platform
        .schedules
        .insert(planned.id.to_string(), planned);
    assert!(matches!(
        apply(
            &mut shard,
            Command::Revert {
                session: id,
                image: Box::new(image.clone()),
                branch: 10,
                now_ms: NOW
            }
        ),
        Response::Rejected { .. }
    ));
    apply(
        &mut shard,
        Command::RevertPrepare {
            session: id,
            incarnation: 1,
            generation: 1,
            current_branch: 0,
            expected_pending: None,
            branch: 10,
        },
    );
    let expected = shard.sessions[&id].mutation_revision;
    assert!(matches!(
        apply(
            &mut shard,
            Command::ScheduleRestore {
                session: id,
                image: Box::new(image),
                branch: 10,
                expected_revision: expected,
                permits: Vec::new(),
                now_ms: NOW
            }
        ),
        Response::Rejected { .. }
    ));
    let mut legacy = session(SessionId::new());
    legacy.active_protocol_version = 3;
    let id = *legacy.sessions.keys().next().unwrap();
    let planned = schedule(id);
    assert!(matches!(
        apply(
            &mut legacy,
            Command::Platform {
                session: id,
                action: Op::CreateSchedule {
                    schedule: Box::new(planned)
                },
                now_ms: NOW,
                seed: EventId::new()
            }
        ),
        Response::Value { .. }
    ));
    let stored = serde_json::to_value(&legacy).unwrap();
    assert!(stored.get("schedule_inventory").is_none());
    assert!(stored.get("registry_revision").is_none());
}

#[test]
fn existing_schedule_retry_requires_the_same_history_but_preserves_lost_reply_idempotence() {
    let id = SessionId::new();
    let mut shard = session(id);
    let planned = schedule(id);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    assert!(matches!(
        admit(&mut shard, held.clone(), planned.clone()),
        Response::Value { .. }
    ));
    let accepted = serde_json::to_value(&shard.sessions[&id]).unwrap();
    assert!(shard.sessions[&id].mutation_revision > held.context.revision);
    assert!(
        matches!(
            admit(&mut shard, held.clone(), planned.clone()),
            Response::Value { .. }
        ),
        "the committed create's own revision increment must not break a lost-reply retry"
    );
    assert_eq!(
        serde_json::to_value(&shard.sessions[&id]).unwrap(),
        accepted
    );
    for context in [
        Context {
            incarnation: held.context.incarnation + 1,
            ..held.context
        },
        Context {
            generation: held.context.generation + 1,
            ..held.context
        },
        Context {
            branch: held.context.branch + 1,
            ..held.context
        },
    ] {
        let stale = Permit {
            context,
            ..held.clone()
        };
        assert!(
            matches!(
                admit(&mut shard, stale, planned.clone()),
                Response::Rejected { .. }
            ),
            "existing schedule must not bypass history authority: {context:?}"
        );
        assert_eq!(
            serde_json::to_value(&shard.sessions[&id]).unwrap(),
            accepted
        );
    }
    assert_eq!(shard.sessions[&id].platform.active(), 1);
    assert_eq!(
        directory.orgs.orgs["org"]
            .schedule_quota
            .as_ref()
            .unwrap()
            .permits
            .len(),
        1
    );
}

#[test]
fn rebuilding_an_old_active_schedule_cannot_reclaim_released_capacity() {
    let id = SessionId::new();
    let other = SessionId::new();
    let mut shard = session(id);
    let planned = schedule(id);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    assert!(matches!(
        admit(&mut shard, held.clone(), planned.clone()),
        Response::Value { .. }
    ));
    let mut historical = shard.sessions[&id].clone();
    apply(
        &mut shard,
        Command::Platform {
            session: id,
            action: Op::UpdateSchedule {
                id: planned.id,
                change: ScheduleChange {
                    enabled: Some(false),
                    ..Default::default()
                },
            },
            now_ms: NOW,
            seed: EventId::new(),
        },
    );
    let expected = Context::of(&shard.sessions[&id], shard.incarnation);
    let Response::Value { value } = apply(
        &mut shard,
        Command::ScheduleFence {
            session: id,
            expected,
        },
    ) else {
        panic!("fence")
    };
    assert!(matches!(
        apply(
            &mut directory,
            Command::ScheduleQuota {
                org: "org".into(),
                operation: DirectoryOp::Release {
                    permit: held.clone(),
                    fence: Some(serde_json::from_value(value).unwrap()),
                    deleted: false
                },
                now_ms: NOW
            }
        ),
        Response::Ok
    ));
    let other_plan = schedule(other);
    let _other_held = taken(reserve(
        &mut directory,
        permit(&session(other), other, other_plan.id),
    ));
    suspend_restored(&mut historical);
    historical.branch += 1;
    shard.incarnation = 2;
    shard.sessions.insert(id, historical);
    shard.schedule_inventory.rebuild(&shard.sessions);
    assert_eq!(shard.sessions[&id].platform.active(), 0);
    assert_eq!(shard.schedule_inventory.pending_page(None).len(), 1);
    let pending = serde_json::to_value(&shard.sessions[&id]).unwrap();
    assert!(matches!(
        admit(&mut shard, held, planned.clone()),
        Response::Rejected { .. }
    ));
    assert_eq!(
        serde_json::to_value(&shard.sessions[&id]).unwrap(),
        pending,
        "rejected historical admission must retain disabled state and recovery intent"
    );
    assert_eq!(shard.schedule_inventory.pending_page(None).len(), 1);
    assert!(matches!(
        reserve(&mut directory, permit(&shard, id, planned.id)),
        Response::Rejected { .. }
    ));
    assert_eq!(shard.sessions[&id].platform.active(), 0);
}

#[test]
fn recovered_schedule_reacquires_capacity_and_keeps_its_pending_trigger() {
    let id = SessionId::new();
    let mut shard = session(id);
    let mut planned = schedule(id);
    let overdue = chrono::DateTime::from_timestamp_millis(NOW - 1).unwrap();
    planned.scheduled_at = Some(overdue);
    planned.next_trigger_at = Some(overdue);
    shard
        .sessions
        .get_mut(&id)
        .unwrap()
        .platform
        .schedules
        .insert(planned.id.to_string(), planned.clone());
    suspend_restored(shard.sessions.get_mut(&id).unwrap());
    shard.schedule_inventory.rebuild(&shard.sessions);
    let stored = serde_json::to_vec(&shard).unwrap();
    let mut shard: ShardState = serde_json::from_slice(&stored).unwrap();
    shard.resolve_definitions();
    assert_eq!(shard.schedule_inventory.pending_page(None).len(), 1);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    let response = apply(
        &mut shard,
        Command::ScheduleAdmission {
            session: id,
            permit: held,
            action: Op::UpdateSchedule {
                id: planned.id,
                change: ScheduleChange {
                    enabled: Some(true),
                    ..Default::default()
                },
            },
            now_ms: NOW,
            seed: EventId::new(),
        },
    );
    assert!(matches!(response, Response::Value { .. }));
    let restored = &shard.sessions[&id].platform.schedules[&planned.id.to_string()];
    assert!(restored.enabled);
    assert_eq!(restored.next_trigger_at, Some(overdue));
    assert!(
        shard.sessions[&id]
            .platform
            .quota_reauthorization_required
            .is_empty()
    );
    assert!(shard.schedule_inventory.pending_page(None).is_empty());
    assert_eq!(shard.schedule_inventory.page("org", None).0.len(), 1);
}

#[test]
fn cancellation_of_recovery_fences_a_delayed_permit_and_never_auto_resumes() {
    let id = SessionId::new();
    let mut shard = session(id);
    let planned = schedule(id);
    shard
        .sessions
        .get_mut(&id)
        .unwrap()
        .platform
        .schedules
        .insert(planned.id.to_string(), planned.clone());
    suspend_restored(shard.sessions.get_mut(&id).unwrap());
    shard.schedule_inventory.rebuild(&shard.sessions);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    let cancelled = apply(
        &mut shard,
        Command::Platform {
            session: id,
            action: Op::UpdateSchedule {
                id: planned.id,
                change: ScheduleChange {
                    enabled: Some(false),
                    ..Default::default()
                },
            },
            now_ms: NOW,
            seed: EventId::new(),
        },
    );
    assert!(matches!(cancelled, Response::Value { .. }));
    let late = apply(
        &mut shard,
        Command::ScheduleAdmission {
            session: id,
            permit: held,
            action: Op::UpdateSchedule {
                id: planned.id,
                change: ScheduleChange {
                    enabled: Some(true),
                    ..Default::default()
                },
            },
            now_ms: NOW,
            seed: EventId::new(),
        },
    );
    assert!(matches!(late, Response::Rejected { .. }));
    assert_eq!(shard.sessions[&id].platform.active(), 0);
    assert!(
        shard.sessions[&id]
            .platform
            .quota_reauthorization_required
            .is_empty()
    );
    assert!(shard.schedule_inventory.pending_page(None).is_empty());
}

#[test]
fn restored_schedule_fence_cannot_be_bypassed_before_protocol_finalization() {
    let id = SessionId::new();
    let mut shard = session(id);
    let planned = schedule(id);
    shard
        .sessions
        .get_mut(&id)
        .unwrap()
        .platform
        .schedules
        .insert(planned.id.to_string(), planned.clone());
    suspend_restored(shard.sessions.get_mut(&id).unwrap());
    shard.active_protocol_version = 3;
    for action in [
        Op::UpdateSchedule {
            id: planned.id,
            change: ScheduleChange {
                enabled: Some(true),
                ..Default::default()
            },
        },
        Op::TriggerSchedule { id: planned.id },
    ] {
        assert!(matches!(
            apply(
                &mut shard,
                Command::Platform {
                    session: id,
                    action,
                    now_ms: NOW,
                    seed: EventId::new()
                }
            ),
            Response::Rejected { .. }
        ));
    }
    // An inconsistent producer must not finalize an enabled recovery marker.
    shard
        .sessions
        .get_mut(&id)
        .unwrap()
        .platform
        .schedules
        .get_mut(&planned.id.to_string())
        .unwrap()
        .enabled = true;
    assert!(matches!(
        apply(
            &mut shard,
            Command::BumpProtocol {
                version: 4,
                members: Vec::new()
            }
        ),
        Response::Rejected { .. }
    ));
    assert_eq!(shard.active_protocol_version(), 3);
}

#[test]
fn recovery_inventory_pages_remain_bounded_and_do_not_forget_a_later_session() {
    let mut shard = ShardState::default();
    for _ in 0..17 {
        let id = SessionId::new();
        let mut state = session(id).sessions.remove(&id).unwrap();
        let planned = schedule(id);
        state
            .platform
            .schedules
            .insert(planned.id.to_string(), planned);
        suspend_restored(&mut state);
        shard.sessions.insert(id, state);
    }
    shard.schedule_inventory.rebuild(&shard.sessions);
    let mut after = None;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let page = shard.schedule_inventory.pending_page(after.as_deref());
        assert!(page.len() <= 8);
        if page.is_empty() {
            break;
        }
        for (key, session, schedule) in page {
            assert!(seen.insert((session.uuid(), schedule.uuid())));
            after = Some(key);
        }
    }
    assert_eq!(seen.len(), 17);
}

#[test]
fn a_lost_schedule_restore_reply_can_retry_its_exact_command() {
    let id = SessionId::new();
    let mut shard = session(id);
    let mut image = shard.sessions[&id].clone();
    let planned = schedule(id);
    let mut directory = directory(1);
    let held = taken(reserve(&mut directory, permit(&shard, id, planned.id)));
    image
        .platform
        .schedules
        .insert(planned.id.to_string(), planned);
    assert!(matches!(
        apply(
            &mut shard,
            Command::RevertPrepare {
                session: id,
                incarnation: 1,
                generation: 1,
                current_branch: 0,
                expected_pending: None,
                branch: 10
            }
        ),
        Response::Ok
    ));
    let command = Command::ScheduleRestore {
        session: id,
        image: Box::new(image),
        branch: 10,
        expected_revision: shard.sessions[&id].mutation_revision,
        permits: vec![held],
        now_ms: NOW,
    };
    assert!(matches!(apply(&mut shard, command.clone()), Response::Ok));
    let revision = shard.sessions[&id].mutation_revision;
    assert!(matches!(apply(&mut shard, command), Response::Duplicate));
    assert_eq!(shard.sessions[&id].mutation_revision, revision);
    assert_eq!(shard.sessions[&id].platform.active(), 1);
}
