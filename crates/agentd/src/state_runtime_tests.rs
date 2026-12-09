use super::*;
use serde_json::json;
use std::sync::Arc;
fn runtime() -> serde_json::Value {
    json!({"capabilities":[{"ref":"injected:custom_context","config":{"runtime_services":{"session_spend":true}}}]})
}
fn state() -> (ShardState, SessionId) {
    let mut state = ShardState {
        active_protocol_version: 5,
        ..Default::default()
    };
    let session = SessionId::new();
    state.sessions.insert(
        session,
        SessionState {
            definition: Arc::new(runtime()),
            ..Default::default()
        },
    );
    (state, session)
}
fn refused_unchanged(mut state: ShardState, command: Command) {
    let before = serde_json::to_value(&state).unwrap();
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(command, &mut changes),
        Response::Rejected { .. }
    ));
    assert!(changes.is_empty());
    assert_eq!(serde_json::to_value(&state).unwrap(), before);
}
#[test]
fn current_and_pending_runtime_declarations_cannot_be_dropped() {
    for pending in [false, true] {
        let (mut state, session) = state();
        if pending {
            let image = state.sessions.get_mut(&session).unwrap();
            image.definition = Arc::new(json!({}));
            image.next_definition = Some(runtime());
        }
        refused_unchanged(
            state,
            Command::Redefine {
                session,
                definition: json!({}),
            },
        );
    }
    let (mut state, session) = state();
    state.sessions.get_mut(&session).unwrap().next_definition = Some(json!({}));
    assert!(
        required_at_claim(&state.sessions[&session]),
        "the current requirement survives a bad pending declaration"
    );
}
#[test]
fn old_full_writer_cannot_clear_policy_or_smuggle_legacy_agent_packages() {
    let (mut state, _) = state();
    state
        .orgs
        .orgs
        .entry("g".into())
        .or_default()
        .runtime_policy = Some(Default::default());
    let update = crate::dp::ConfigUpdate {
        epoch: 2,
        version: 100,
        base_version: 0,
        changes: vec![],
    };
    refused_unchanged(
        state.clone(),
        Command::Config {
            org: "g".into(),
            update: update.clone(),
            now_ms: 1000,
        },
    );
    let mut remove = update.clone();
    remove.base_version = 1;
    remove.changes = vec![
        ConfigChange::Removal {
            of: "policy".into(),
            id: "runtime".into(),
        }
        .to_value(),
    ];
    refused_unchanged(
        state,
        Command::Config {
            org: "g".into(),
            update: remove,
            now_ms: 1000,
        },
    );
}
#[test]
fn a_nested_batch_is_preflighted_before_any_earlier_write() {
    let mut state = ShardState {
        active_protocol_version: 5,
        ..Default::default()
    };
    let session = SessionId::new();
    state.sessions.insert(session, SessionState::default());
    refused_unchanged(
        state,
        Command::Batch {
            commands: vec![
                Command::Redefine {
                    session,
                    definition: runtime(),
                },
                Command::Chain {
                    commands: vec![Command::Redefine {
                        session,
                        definition: json!({}),
                    }],
                },
            ],
        },
    );
}
#[test]
fn optional_capabilities_may_be_removed_while_the_runtime_profile_remains() {
    let (mut state, session) = state();
    let mut old = runtime();
    old["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!({"ref":"optional_feature"}));
    state.sessions.get_mut(&session).unwrap().definition = Arc::new(old);
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(
            Command::Redefine {
                session,
                definition: runtime()
            },
            &mut changes
        ),
        Response::Value { .. }
    ));
}
#[test]
fn legacy_images_refuse_downgrade_and_runtime_forks_require_five() {
    let (state, session) = state();
    refused_unchanged(
        state,
        Command::Import {
            session,
            image: Box::new(SessionState::default()),
        },
    );
    let image = SessionState {
        definition: Arc::new(runtime()),
        ..Default::default()
    };
    assert_eq!(
        Command::ScheduleRestore {
            session: SessionId::new(),
            image: Box::new(image.clone()),
            branch: 1,
            expected_revision: 0,
            permits: Vec::new(),
            now_ms: 0,
        }
        .minimum_write_protocol(),
        5
    );
    assert_eq!(
        Command::ImportFork {
            session: SessionId::new(),
            image: Box::new(image)
        }
        .minimum_write_protocol(),
        5
    );
}

#[test]
fn agent_catalog_downgrades_and_malformed_policy_refuse_before_mutation() {
    let (mut state, _) = state();
    let config = state.orgs.orgs.entry("g".into()).or_default();
    config.runtime_policy = Some(Default::default());
    config.agents.insert(
        "a".into(),
        crate::dp::AgentDefinition {
            agent_id: "a".into(),
            revision: 1,
            format: 1,
            package: runtime(),
            card: None,
        },
    );
    let legacy = ConfigChange::Agent(crate::dp::AgentDefinition {
        agent_id: "a".into(),
        revision: 2,
        format: 1,
        package: json!({}),
        card: None,
    })
    .to_value();
    let update = crate::dp::ConfigUpdate {
        epoch: 0,
        version: 2,
        base_version: 1,
        changes: vec![legacy],
    };
    refused_unchanged(
        state.clone(),
        Command::Config {
            org: "g".into(),
            update,
            now_ms: 999,
        },
    );
    let update = crate::dp::ConfigUpdate {
        epoch: 1,
        version: 2,
        base_version: 0,
        changes: vec![json!({"kind":"RuntimePolicy","approval":"malformed"})],
    };
    refused_unchanged(
        state,
        Command::Config {
            org: "g".into(),
            update,
            now_ms: 999,
        },
    );
}
#[test]
fn monetary_deltas_retain_committed_runtime_policy() {
    let (mut state, _) = state();
    let config = state.orgs.orgs.entry("g".into()).or_default();
    config.runtime_policy = Some(Default::default());
    config.applied_version = 1;
    let update = crate::dp::ConfigUpdate {
        epoch: 0,
        version: 2,
        base_version: 1,
        changes: vec![ConfigChange::Policy(Default::default()).to_value()],
    };
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(
            Command::Config {
                org: "g".into(),
                update,
                now_ms: 999
            },
            &mut changes
        ),
        Response::Value { .. }
    ));
    assert!(state.orgs.orgs["g"].runtime_policy.is_some());
    assert_eq!(state.orgs.orgs["g"].applied_version, 2);
}

#[test]
fn a_single_update_cannot_install_then_remove_the_runtime_policy() {
    let mut state = ShardState {
        active_protocol_version: 5,
        ..Default::default()
    };
    for of in ["policy", "runtime_policy"] {
        refused_unchanged(
            state.clone(),
            Command::Config {
                org: "g".into(),
                update: crate::dp::ConfigUpdate {
                    epoch: 1,
                    version: 1,
                    base_version: 0,
                    changes: vec![
                        ConfigChange::RuntimePolicy(Default::default()).to_value(),
                        ConfigChange::Removal {
                            of: of.into(),
                            id: "runtime".into(),
                        }
                        .to_value(),
                    ],
                },
                now_ms: 1000,
            },
        );
    }
}
