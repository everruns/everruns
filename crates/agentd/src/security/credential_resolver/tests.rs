use super::*;
use crate::cluster::controller_fixture::Fixture;
use everruns_contracts::runtime::capabilities::injected::{
    CREDENTIAL_TOOL, CREDENTIALS, SessionActor,
};
use everruns_contracts::typed_id::MessageId;

const URL: &str = "https://93.184.215.14/api/v1/injected/credentials/mcp";

fn resolver(fixture: &Fixture, session: SessionId) -> McpConnections {
    McpConnections::new(crate::lookups::org_lookups(Some(&fixture.material), session).unwrap())
}

#[tokio::test]
async fn a_bound_connection_signs_its_actor_and_never_transmits_identity_arguments() {
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(CREDENTIAL_TOOL, json!({"ok": "token"}))],
    );
    let session = SessionId::new();
    let message = MessageId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(message, "usr_actor".into());
    let connection = resolver(&fixture, session)
        .for_execution(message.uuid())
        .unwrap();
    assert_eq!(
        connection
            .get_connection_token(session, "github")
            .await
            .unwrap()
            .as_deref(),
        Some("token")
    );
    let asked = fixture.asked.lock();
    let (tool, arguments, actor) = &asked[0];
    assert_eq!(tool, CREDENTIAL_TOOL);
    assert_eq!(
        arguments,
        &json!({"call": "connection_token", "params": {"provider": "github"}})
    );
    assert_eq!(
        actor.as_ref(),
        Some(&SessionActor {
            sub: "usr_actor".into(),
            turn: Some(message.uuid().to_string())
        })
    );
}

#[tokio::test]
async fn github_requests_and_replies_keep_the_access_and_installation_evidence() {
    let evidence = json!({
        "repositories": ["acme/app"],
        "permissions": {"contents": "read"},
        "expires_at": "2026-12-08T09:00:00Z",
    });
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({"ok": {
                "token": "ghs_secret", "acted_as": "service", "github_installation_scope": evidence,
            }}),
        )],
    );
    let session = SessionId::new();
    let access = GitHubAccess::new(McpServerActsAs::UserOrService, &[("contents", "read")])
        .for_repository("acme/app");
    let reply = resolver(&fixture, session)
        .get_github_token(session, &access)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.token, "ghs_secret");
    assert_eq!(reply.acted_as, McpServerActsAs::Service);
    let proof = reply.github_installation_scope.unwrap();
    assert_eq!(proof.repositories, vec!["acme/app"]);
    assert_eq!(proof.permissions["contents"], "read");
    assert_eq!(proof.expires_at.to_rfc3339(), "2026-12-08T09:00:00+00:00");
    let asked = fixture.asked.lock();
    assert_eq!(asked[0].1["call"], "github_token");
    assert_eq!(asked[0].1["params"], json!({"access": access}));
}

#[tokio::test]
async fn service_credentials_keep_the_provider_metadata() {
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({"ok": {
                "api_key": "service-secret", "metadata": {"account": "workspace"},
            }}),
        )],
    );
    let session = SessionId::new();
    let reply = resolver(&fixture, session)
        .get_service_api_key_connection(session, "example")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.api_key, "service-secret");
    assert_eq!(reply.metadata, Some(json!({"account": "workspace"})));
    let asked = fixture.asked.lock();
    assert_eq!(
        asked[0].1,
        json!({"call": "service_api_key", "params": {"provider": "example"}})
    );
    assert_eq!(
        asked[0].2, None,
        "a service lookup has no substituted actor"
    );
}

#[tokio::test]
async fn malformed_or_ambiguous_credential_replies_fail_without_echoing_secrets() {
    for answer in [
        json!({"ok": ["secret-reply"]}),
        json!({"ok": "secret-reply", "error": {"kind": 2, "message": "no"}}),
        json!({"error": {"kind": "secret-reply", "message": "no"}}),
        json!({"error": {"kind": 2}}),
        json!({}),
    ] {
        let fixture = Fixture::new(CREDENTIALS, URL, &[(CREDENTIAL_TOOL, answer)]);
        let session = SessionId::new();
        let error = resolver(&fixture, session)
            .get_connection_token(session, "github")
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("secret-reply"));
        assert_eq!(
            fixture.asked.lock().len(),
            1,
            "no identity fallback or retry"
        );
    }
}

#[tokio::test]
async fn forbidden_replies_stay_refusals_and_unknown_error_kinds_fail_closed() {
    for (kind, refused) in [(2, true), (4, false), (999, false)] {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(
                CREDENTIAL_TOOL,
                json!({"error": {
                    "kind": kind, "message": "credential refused",
                }}),
            )],
        );
        let session = SessionId::new();
        let error = resolver(&fixture, session)
            .get_connection_token(session, "github")
            .await
            .unwrap_err();
        assert_eq!(matches!(error, AgentLoopError::Refused(_)), refused);
        assert_eq!(fixture.asked.lock().len(), 1);
    }
}

#[tokio::test]
async fn a_credential_adapter_cannot_be_reused_for_another_session() {
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(CREDENTIAL_TOOL, json!({"ok": "must-not-be-served"}))],
    );
    let original = SessionId::new();
    let other = SessionId::new();
    let error = resolver(&fixture, original)
        .get_connection_token(other, "github")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("own group"));
    assert!(fixture.asked.lock().is_empty());
}

#[tokio::test]
async fn additive_reply_metadata_does_not_break_credential_resolution() {
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({
                "ok": "token", "protocol": {"capabilities": ["future-optional-field"]},
            }),
        )],
    );
    let session = SessionId::new();
    assert_eq!(
        resolver(&fixture, session)
            .get_connection_token(session, "github")
            .await
            .unwrap()
            .as_deref(),
        Some("token")
    );
}

#[tokio::test]
async fn an_operator_declared_credential_capability_is_used_without_a_control_plane() {
    let fixture = Fixture::new(
        "vault",
        URL,
        &[(CREDENTIAL_TOOL, json!({"ok": "external-token"}))],
    );
    *fixture.executor.credential_hook.lock() = Some(format!("vault={URL}").parse().unwrap());
    let session = SessionId::new();
    let token = resolver(&fixture, session)
        .get_connection_token(session, "custom")
        .await
        .unwrap();
    assert_eq!(token.as_deref(), Some("external-token"));
    let asked = fixture.asked.lock();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1["call"], "connection_token");
    assert_eq!(asked[0].1["params"], json!({"provider": "custom"}));
}

#[tokio::test]
async fn an_explicit_credential_resolvers_refusal_cannot_fall_back_to_the_controller() {
    let fixture = Fixture::new(
        "vault",
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({"error": {"kind": 2, "message": "not granted"}}),
        )],
    );
    *fixture.executor.credential_hook.lock() = Some(format!("vault={URL}").parse().unwrap());
    let session = SessionId::new();
    let error = resolver(&fixture, session)
        .get_connection_token(session, "custom")
        .await
        .unwrap_err();
    assert!(matches!(error, AgentLoopError::Refused(_)));
    assert_eq!(fixture.asked.lock().len(), 1);
}

/// Roles must never be resolved through the sandbox-key fallback.
struct SandboxOnlyKeys;

#[async_trait::async_trait]
impl UserConnectionResolver for SandboxOnlyKeys {
    async fn get_connection_token(
        &self,
        _session: SessionId,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    async fn roles(
        &self,
        _session: SessionId,
        _request: everruns_contracts::roles::RolesQuery,
    ) -> Result<Option<everruns_contracts::roles::RolesResponse>> {
        panic!("roles must use the declared credential port, never sandbox keys")
    }
}

#[tokio::test]
async fn role_authority_uses_the_bound_speaker_through_the_host_adapter() {
    use everruns_contracts::roles::{RolesQuery, RolesRequest, RolesResponse};
    let fixture = Fixture::new(
        "custom_roles",
        "https://93.184.215.14/operator/role-authority/mcp",
        &[(
            CREDENTIAL_TOOL,
            json!({"ok": {
                "kind": "authority", "role_set": "Repository", "roles": ["Maintainer"],
                "can_steer": true
            }}),
        )],
    );
    *fixture.executor.credential_hook.lock() = Some(
        "custom_roles=https://93.184.215.14/operator/role-authority/mcp"
            .parse()
            .unwrap(),
    );
    let session = SessionId::new();
    let input = MessageId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(input, "usr_speaker".into());
    fixture.executor.open.lock().insert(
        session,
        SessionActor {
            sub: "usr_later_speaker".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        },
    );
    let connection =
        crate::lookups::connections(Arc::new(SandboxOnlyKeys), Some(&fixture.material), session)
            .for_execution(input.uuid())
            .unwrap();
    let query = RolesQuery {
        role_set: "Repository".into(),
        request: RolesRequest::Authority,
    };
    let answer = connection
        .roles(session, query.clone())
        .await
        .unwrap()
        .unwrap();
    let RolesResponse::Authority(authority) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(authority.roles, vec!["Maintainer"]);
    let asked = fixture.asked.lock();
    assert_eq!(
        asked[0].1,
        json!({"call": "roles", "params": {"request": query}})
    );
    assert_eq!(
        asked[0].2,
        Some(SessionActor {
            sub: "usr_speaker".into(),
            turn: Some(input.uuid().to_string()),
        })
    );
    assert_eq!(fixture.turns.lock()[0], Some(input.uuid().to_string()));
}

#[tokio::test]
async fn querying_an_approver_never_substitutes_the_turns_signed_actor() {
    use everruns_contracts::roles::{RolesQuery, RolesRequest};
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({"ok": {
                "kind": "authority", "roles": [], "can_steer": false
            }}),
        )],
    );
    let session = SessionId::new();
    let input = MessageId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(input, "usr_requester".into());
    let connection = resolver(&fixture, session)
        .for_execution(input.uuid())
        .unwrap();
    let approver = Uuid::new_v4().to_string();
    let query = RolesQuery {
        role_set: "Repository".into(),
        request: RolesRequest::Approver { user_id: approver },
    };
    connection
        .roles(session, query.clone())
        .await
        .unwrap()
        .unwrap();
    let asked = fixture.asked.lock();
    assert_eq!(
        asked[0].1,
        json!({"call": "roles", "params": {"request": query}})
    );
    assert_eq!(asked[0].2.as_ref().unwrap().sub, "usr_requester");
    assert_eq!(
        asked[0].2.as_ref().unwrap().turn,
        Some(input.uuid().to_string())
    );
}

#[tokio::test]
async fn an_unattended_role_lookup_keeps_its_input_without_borrowing_the_open_person() {
    use everruns_contracts::roles::{RolesQuery, RolesRequest};
    let fixture = Fixture::new(
        CREDENTIALS,
        URL,
        &[(
            CREDENTIAL_TOOL,
            json!({"ok": {
                "kind": "authority", "roles": [], "can_steer": false
            }}),
        )],
    );
    let session = SessionId::new();
    let input = MessageId::new();
    fixture.executor.open.lock().insert(
        session,
        SessionActor {
            sub: "usr_unrelated".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        },
    );
    let connection = resolver(&fixture, session)
        .for_execution(input.uuid())
        .unwrap();
    connection
        .roles(
            session,
            RolesQuery {
                role_set: "Repository".into(),
                request: RolesRequest::Authority,
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fixture.asked.lock()[0].2, None);
    assert_eq!(fixture.turns.lock()[0], Some(input.uuid().to_string()));
}

#[tokio::test]
async fn a_role_port_cannot_be_reused_for_another_session() {
    use everruns_contracts::roles::{RolesQuery, RolesRequest};
    let fixture = Fixture::new(CREDENTIALS, URL, &[(CREDENTIAL_TOOL, json!({"ok": null}))]);
    let session = SessionId::new();
    let connection = resolver(&fixture, session)
        .for_execution(MessageId::new().uuid())
        .unwrap();
    let error = connection
        .roles(
            SessionId::new(),
            RolesQuery {
                role_set: "Repository".into(),
                request: RolesRequest::Authority,
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("own group"));
    assert!(fixture.asked.lock().is_empty());
}

#[tokio::test]
async fn a_role_port_refusal_never_falls_back_to_another_authority() {
    use everruns_contracts::roles::{RolesQuery, RolesRequest};
    for answer in [
        json!({"error": {"kind": 2, "message": "role request refused"}}),
        json!({"error": {"kind": 999, "message": "role service unavailable"}}),
        json!({"ok": "malformed-role-answer"}),
    ] {
        let fixture = Fixture::new(CREDENTIALS, URL, &[(CREDENTIAL_TOOL, answer)]);
        let session = SessionId::new();
        let connection = crate::lookups::connections(
            Arc::new(SandboxOnlyKeys),
            Some(&fixture.material),
            session,
        )
        .for_execution(MessageId::new().uuid())
        .unwrap();
        assert!(
            connection
                .roles(
                    session,
                    RolesQuery {
                        role_set: "Repository".into(),
                        request: RolesRequest::Authority,
                    }
                )
                .await
                .is_err()
        );
        assert_eq!(
            fixture.asked.lock().len(),
            1,
            "no alternate authority or identity retry"
        );
    }
}
