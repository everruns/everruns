//! The state-machine fence also covers claims bypassing executor pull.
use crate::state::{Command, Response, SessionState, ShardState};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde_json::json;
fn required() -> serde_json::Value {
    json!({"capabilities":[{"ref":"injected:custom","config":{"runtime_services":{"cli":[{"root":"custom","tool":"execute","parameter":"commands"}]}}}]})
}
#[test]
fn required_current_or_next_definition_refuses_legacy_claim_without_mutation() {
    for pending in [false, true] {
        let session = SessionId::new();
        let mut image = SessionState::default();
        image.authority.binding = Some(everruns::hosting::SessionBinding {
            framework: 1,
            behavior: everruns::hosting::AgentBuild::new("agent", "build-1"),
            harness: None,
            environment: None,
            metadata: serde_json::Value::Null,
        });
        image.authority.runnable = true;
        if pending {
            image.next_definition = Some(required());
        } else {
            image.definition = std::sync::Arc::new(required());
        }
        let mut state = ShardState::default();
        state.sessions.insert(session, image);
        let mut changes = Vec::new();
        let claim = |supported| Command::Claim {
            session,
            holder: "executor".into(),
            node: 1,
            ttl_ms: 1000,
            now_ms: 100,
            claim_id: Some(EventId::new()),
            injected_runtime: supported,
        };
        assert!(matches!(
            state.apply(claim(false), &mut changes),
            Response::Rejected { .. }
        ));
        assert!(changes.is_empty());
        assert!(state.sessions[&session].authority.holder.is_none());
        assert_eq!(claim(true).minimum_write_protocol(), 5);
        assert_eq!(claim(false).minimum_write_protocol(), 1);
        assert!(
            matches!(state.apply(claim(true),&mut changes),Response::Value{value} if !value.is_null())
        );
    }
}
#[test]
fn declarations_and_moved_images_cannot_enter_protocol_four() {
    let session = SessionId::new();
    let image = SessionState {
        next_definition: Some(required()),
        ..Default::default()
    };
    assert_eq!(
        Command::Redefine {
            session,
            definition: required()
        }
        .minimum_write_protocol(),
        5
    );
    assert_eq!(
        Command::Import {
            session,
            image: Box::new(image)
        }
        .minimum_write_protocol(),
        5
    );
}

#[test]
fn typed_policy_requires_protocol_five_before_persistence_or_emission() {
    use everruns_contracts::dataplane::{ConfigChange, ConfigUpdate, INJECTED_RUNTIME_SERVICES};
    let update = ConfigUpdate {
        epoch: 1,
        version: 1,
        base_version: 0,
        changes: vec![ConfigChange::RuntimePolicy(Default::default()).to_value()],
    };
    assert!(
        update
            .required_features()
            .unwrap()
            .contains(INJECTED_RUNTIME_SERVICES)
    );
    assert_eq!(
        Command::Config {
            org: "tenant".into(),
            update,
            now_ms: 0
        }
        .minimum_write_protocol(),
        5
    );
    let malformed = ConfigUpdate {
        epoch: 1,
        version: 1,
        base_version: 0,
        changes: vec![json!({"kind":"RuntimePolicy","egress":true})],
    };
    assert!(
        malformed.required_features().is_err(),
        "known malformed policy must not be silently skipped"
    );
}
