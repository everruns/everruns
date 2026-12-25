use std::sync::Arc;

use everruns_contracts::dataplane::Connection;
use everruns_contracts::session_sandbox::SessionSandboxCredential;
use everruns_contracts::typed_id::SessionId;
use everruns_core::McpServerActsAs;
use everruns_core::connection_services::UserConnectionResolver;
use parking_lot::Mutex;
use serde_json::json;

use super::connections;
use crate::providers::OrgMaterial;

/// An org's material: what the control plane pushed, and no control plane
/// server (a standalone shard, or one whose create brought none).
#[derive(Default)]
struct Material {
    /// What the control plane pushed: settings and secrets, by id.
    policy: Mutex<Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>>,
    policy_failed: std::sync::atomic::AtomicBool,
    secrets: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    owner: Mutex<Option<String>>,
    group: Mutex<Option<String>>,
}

#[async_trait::async_trait]
impl OrgMaterial for Material {
    fn tenant(&self, _session: SessionId) -> Option<String> {
        Some(self.group.lock().clone().unwrap_or_else(|| "org-a".into()))
    }

    async fn connection(&self, _org: &str, _id: &str) -> anyhow::Result<Option<Connection>> {
        Ok(None)
    }
    async fn runtime_policy(
        &self,
        _org: &str,
    ) -> anyhow::Result<Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>> {
        anyhow::ensure!(
            !self
                .policy_failed
                .load(std::sync::atomic::Ordering::Relaxed),
            "directory unavailable"
        );
        Ok(self.policy.lock().clone())
    }

    async fn secret(&self, _org: &str, _secret_id: &str) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("no secrets")
    }

    async fn open_secret(
        &self,
        _org: &str,
        secret_id: &str,
    ) -> anyhow::Result<Option<crate::mcp::OpenedSecret>> {
        Ok(self
            .secrets
            .lock()
            .get(secret_id)
            .map(|plain| crate::mcp::OpenedSecret {
                revision: 1,
                plain: plain.clone(),
                data_key: [0; 32],
                data_key_id: "dk".into(),
            }))
    }

    fn owner(&self, _session: SessionId) -> Option<String> {
        self.owner.lock().clone()
    }
}

/// Sandbox keys that answer one fixed key.
struct Keys;

#[async_trait::async_trait]
impl UserConnectionResolver for Keys {
    async fn get_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> everruns_contracts::error::Result<Option<String>> {
        Ok(None)
    }

    async fn get_sandbox_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
        _credential: &SessionSandboxCredential,
    ) -> everruns_contracts::error::Result<Option<String>> {
        Ok(Some("sandbox-key".into()))
    }
}

fn resolver(material: &Arc<Material>, session: SessionId) -> Arc<dyn UserConnectionResolver> {
    let material: Arc<dyn OrgMaterial> = material.clone();
    connections(Arc::new(Keys), Some(&Arc::downgrade(&material)), session)
}

#[tokio::test]
async fn sandbox_keys_and_mcp_grants_stay_on_the_data_plane() {
    let material = Arc::new(Material::default());
    let session = SessionId::new();
    let resolver = resolver(&material, session);
    let credential = SessionSandboxCredential::default();
    assert_eq!(
        resolver
            .get_sandbox_connection_token(session, "daytona", &credential)
            .await
            .unwrap()
            .as_deref(),
        Some("sandbox-key")
    );
    assert_eq!(
        resolver
            .get_mcp_connection_token(session, "mcp_oauth_docs", McpServerActsAs::Service)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        resolver
            .get_connection_token(session, "mcp_oauth_docs")
            .await
            .unwrap(),
        None
    );
}

/// Without the control plane's credentials server (a standalone shard),
/// the tools get what a host without org settings gives: no connections,
/// no search settings, no approval policy beyond the agent's own.
#[tokio::test]
async fn a_shard_without_a_control_plane_answers_as_a_host_without_org_settings() {
    let material = Arc::new(Material::default());
    let session = SessionId::new();
    let resolver = resolver(&material, session);
    assert_eq!(
        resolver
            .get_connection_token(session, "github")
            .await
            .unwrap(),
        None
    );
    assert!(
        resolver
            .get_web_search_settings(session)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        resolver
            .get_tool_approval_policy(session)
            .await
            .unwrap()
            .is_none()
    );
}

/// The adapter has no arbitrary command tunnel: only the credential MCP
/// protocol's typed operations can cross this boundary.
#[test]
fn only_credential_operations_can_be_named() {
    use everruns_contracts::runtime::capabilities::injected::{CREDENTIAL_CALLS, CredentialCall};
    for name in CREDENTIAL_CALLS {
        let operation: CredentialCall = serde_json::from_value(json!(name)).unwrap();
        assert_eq!(operation.as_str(), name);
    }
    for name in [
        "agents_delete",
        "arbitrary_credential_command",
        "worker_knowledge",
        "platform_command",
    ] {
        assert!(
            serde_json::from_value::<CredentialCall>(json!(name)).is_err(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_credential_adapter_refuses_a_session_that_no_longer_belongs_to_its_group() {
    let material = Arc::new(Material::default());
    let session = SessionId::new();
    let resolver = resolver(&material, session);
    *material.group.lock() = Some("org-b".into());
    let error = resolver
        .get_connection_token(session, "github")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("own group"));
}

/// The org's settings, search keys and each member's own approval settings
/// come from its pushed config, so a tool reads them while the control
/// plane is down.
#[tokio::test]
async fn pushed_org_settings_are_read_without_asking_the_control_plane() {
    use everruns_contracts::dataplane::web_search_key_secret;
    let material = Arc::new(Material::default());
    let account = uuid::Uuid::new_v4();
    *material.policy.lock() = Some(everruns_contracts::runtime::runtime_policy::RuntimePolicy {
        approval: serde_json::from_value(json!({"allowed_modes":["normal"]})).unwrap(),
        ..Default::default()
    });
    material
        .secrets
        .lock()
        .insert(web_search_key_secret(account), b"bs-key".to_vec());
    let session = SessionId::new();
    let resolver = resolver(&material, session);

    let settings = resolver.get_web_search_settings(session).await.unwrap();
    assert!(settings.is_some());
    let key = resolver
        .get_web_search_account_key(session, account)
        .await
        .unwrap();
    assert_eq!(key.as_deref(), Some("bs-key"));
    // Not one of the org's search accounts: none.
    let other = resolver
        .get_web_search_account_key(session, uuid::Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(other, None);

    // The org's policy; no owner, or an owner with nothing pushed: none of
    // their own.
    let policy = resolver
        .get_tool_approval_policy(session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(policy.org.allowed_modes, vec!["normal".to_owned()]);
    assert_eq!(policy.personal, Default::default());
    let owner = uuid::Uuid::new_v4().to_string();
    *material.owner.lock() = Some(owner.clone());
    let none_pushed = resolver
        .get_tool_approval_policy(session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(none_pushed.personal, Default::default());

    // The owner's own settings, pushed for them.
    let personal = everruns_contracts::tool_approval_policy::PersonalToolApproval {
        default_mode: Some("normal".into()),
        ..Default::default()
    };
    material
        .policy
        .lock()
        .as_mut()
        .unwrap()
        .personal_approval
        .insert(owner.clone(), personal.clone());
    let policy = resolver
        .get_tool_approval_policy(session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(policy.personal, personal.sanitized());
}

#[tokio::test]
async fn pushed_egress_grants_are_enforced_and_nothing_is_granted_without_them() {
    let org = everruns_contracts::typed_id::OrgId::new();
    let material = Arc::new(Material::default());
    let weak: Arc<dyn OrgMaterial> = material.clone();
    // Not pushed yet, or no control plane: nothing granted.
    assert!(
        super::org_grant(Some(Arc::downgrade(&weak)), &org)
            .await
            .is_empty()
    );
    assert!(super::org_grant(None, &org).await.is_empty());
    *material.policy.lock() = Some(everruns_contracts::runtime::runtime_policy::RuntimePolicy {
        egress: everruns_contracts::runtime::runtime_policy::RuntimeEgressPolicy {
            patterns: vec!["api.example.com".into()],
            open: false,
        },
        ..Default::default()
    });
    let grant = super::org_grant(Some(Arc::downgrade(&weak)), &org).await;
    assert!(!grant.open);
    let extension = grant.extension.expect("granted");
    assert!(extension.is_url_allowed("https://api.example.com/v1"));
}

mod credentials_server {
    //! Credential lookups through the control plane's credentials server:
    //! one tool call each, acting as the person who sent the message the
    //! lookup names, from the session's record.

    use std::sync::Arc;

    use everruns_contracts::runtime::capabilities::injected::CredentialCall;
    use everruns_contracts::runtime::capabilities::injected::{
        CREDENTIAL_TOOL, CREDENTIALS, SessionActor,
    };
    use everruns_contracts::typed_id::{MessageId, SessionId};
    use serde_json::{Value, json};

    use crate::cluster::controller_fixture::Fixture;

    const URL: &str = "https://93.184.215.14/api/v1/injected/credentials/mcp";

    #[tokio::test]
    async fn a_credential_lookup_acts_as_the_sender_of_the_message_it_names() {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(CREDENTIAL_TOOL, json!({ "ok": { "token": "t0k" } }))],
        );
        let session = SessionId::new();
        let earlier = MessageId::new();
        let open = SessionActor {
            sub: "usr_1".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        };
        fixture.executor.open.lock().insert(session, open.clone());
        fixture
            .executor
            .senders
            .lock()
            .insert(earlier, "usr_2".into());
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let lookup = |input: Value| {
            let lookups = lookups.clone();
            async move {
                lookups
                    .credential(
                        CredentialCall::ConnectionToken,
                        json!({
                            "session_id": session.to_string(),
                            "provider": "github",
                            "input_message_id": input,
                            "acting_user": "usr_forged",
                        }),
                    )
                    .await
                    .unwrap()
                    .unwrap()
            }
        };

        assert_eq!(
            lookup(json!(earlier.uuid().to_string())).await,
            json!({ "token": "t0k" })
        );
        lookup(json!("open")).await;
        lookup(Value::Null).await;

        let asked = fixture.asked.lock();
        assert_eq!(asked.len(), 3);
        let (tool, arguments, act) = &asked[0];
        assert_eq!(tool, CREDENTIAL_TOOL);
        assert_eq!(arguments["call"], "connection_token");
        assert_eq!(arguments["params"], json!({ "provider": "github" }));
        assert_eq!(
            act.as_ref(),
            Some(&SessionActor {
                sub: "usr_2".into(),
                turn: Some(earlier.uuid().to_string()),
            })
        );
        assert_eq!(asked[1].2.as_ref(), Some(&open));
        assert_eq!(asked[2].2, None);
    }

    #[tokio::test]
    async fn a_refused_credential_keeps_its_kind() {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(
                CREDENTIAL_TOOL,
                json!({ "error": { "kind": 3, "message": "no connection" } }),
            )],
        );
        let session = SessionId::new();
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let refused = lookups
            .credential(
                CredentialCall::GithubToken,
                json!({ "session_id": session.to_string(), "input_message_id": null }),
            )
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(refused.kind, 3);
        assert_eq!(refused.message, "no connection");
    }

    /// THREAT[TM-LLM-047]: the org's model accounts for tools that call a
    /// provider themselves are asked of the credentials server for no one,
    /// only for the activation's own session, and the org's decision choice
    /// is kept within the activation instead of crossing per check.
    #[tokio::test]
    async fn the_orgs_model_accounts_are_asked_for_no_one_and_only_for_the_own_session() {
        use everruns_core::connection_services::{ProviderCredentialStore, SystemDecisionModel};

        let binding = json!({
            "model_id": "mdl_1", "provider_id": "prov_1", "provider_type": "openai",
            "model": "gpt-image-2", "profile_key": "p", "api_key": "sk-org",
            "base_url": null, "headers": {},
        });
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(
                CREDENTIAL_TOOL,
                json!({ "ok": { "source": "organization", "binding": binding } }),
            )],
        );
        let session = SessionId::new();
        fixture.executor.open.lock().insert(
            session,
            SessionActor {
                sub: "usr_1".into(),
                turn: Some(MessageId::new().uuid().to_string()),
            },
        );
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let store = super::super::ShardProviderCredentials::new(lookups, session);

        for _ in 0..2 {
            match store.get_system_decision_model(session).await.unwrap() {
                SystemDecisionModel::Organization(binding) => {
                    assert_eq!(binding.api_key, "sk-org");
                }
                SystemDecisionModel::Deployment => panic!("the org's own decision model"),
            }
        }
        assert!(
            store
                .get_decision_model(None, SessionId::new())
                .await
                .is_err(),
            "another session is refused before anything is asked"
        );
        let asked = fixture.asked.lock();
        assert_eq!(asked.len(), 1, "kept within the activation");
        let (tool, arguments, act) = &asked[0];
        assert_eq!(tool, CREDENTIAL_TOOL);
        assert_eq!(arguments["call"], "provider_credentials");
        assert_eq!(arguments["params"]["operation"], "system_decision_model");
        assert_eq!(*act, None, "acts for no one");
    }

    /// Without the control plane's credentials server there is no account:
    /// the deployment answers decisions and tools find no key.
    #[tokio::test]
    async fn without_a_control_plane_the_deployment_decides_and_no_key_is_found() {
        use everruns_core::connection_services::{ProviderCredentialStore, SystemDecisionModel};

        let material: Arc<dyn crate::providers::OrgMaterial> = Arc::new(super::Material::default());
        let session = SessionId::new();
        let lookups = super::super::org_lookups(Some(&Arc::downgrade(&material)), session).unwrap();
        let store = super::super::ShardProviderCredentials::new(lookups, session);
        assert!(matches!(
            store.get_system_decision_model(session).await.unwrap(),
            SystemDecisionModel::Deployment
        ));
        assert!(
            store
                .get_default_provider_credentials("openai")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_image_model(None, session)
                .await
                .unwrap()
                .is_none()
        );
    }

    /// A tool's scoped credentials (web_fetch's `$NAME` bindings) are the
    /// credentials server's `credential_service` call, acting as the sender
    /// of the message the invocation names; the values go back to the tool.
    #[tokio::test]
    async fn scoped_credentials_are_asked_as_the_sender_of_the_invocations_message() {
        use everruns_contracts::runtime::credential_services::{
            CredentialInvocation, CredentialService,
        };
        use everruns_contracts::runtime::resource_access::CredentialUsage;

        let fixture = Fixture::new(CREDENTIALS, URL, &[(CREDENTIAL_TOOL, json!({ "ok": [] }))]);
        let session = SessionId::new();
        let message = MessageId::new();
        fixture
            .executor
            .senders
            .lock()
            .insert(message, "usr_2".into());
        let credentials = super::super::ShardCredentials {
            material: fixture.material.clone(),
        };
        let listed = credentials
            .list(
                CredentialInvocation {
                    session_id: session,
                    input_message_id: message.uuid(),
                },
                CredentialUsage::User,
            )
            .await
            .unwrap();
        assert!(listed.is_empty());

        let asked = fixture.asked.lock();
        let (tool, arguments, act) = &asked[0];
        assert_eq!(tool, CREDENTIAL_TOOL);
        assert_eq!(arguments["call"], "credential_service");
        assert_eq!(
            arguments["params"],
            json!({
                "operation": "list",
                "params": { "usage": "user" },
            })
        );
        assert_eq!(
            act.as_ref(),
            Some(&SessionActor {
                sub: "usr_2".into(),
                turn: Some(message.uuid().to_string()),
            })
        );
    }

    /// A per-turn MCP grant's token is asked for the session's open turn,
    /// as its person; never kept.
    #[tokio::test]
    async fn an_mcp_grant_token_is_asked_for_the_open_turn() {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(CREDENTIAL_TOOL, json!({ "ok": "mcp-t0k" }))],
        );
        let session = SessionId::new();
        let open = SessionActor {
            sub: "usr_1".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        };
        fixture.executor.open.lock().insert(session, open.clone());
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        for _ in 0..2 {
            let token = lookups
                .open_turn_mcp_token(session, "my_notes", "mcp_oauth_notes", "user")
                .await
                .unwrap();
            assert_eq!(token.as_deref(), Some("mcp-t0k"));
        }
        let asked = fixture.asked.lock();
        assert_eq!(asked.len(), 2, "never kept");
        let (_, arguments, act) = &asked[0];
        assert_eq!(arguments["call"], "mcp_connection_token");
        assert_eq!(
            arguments["params"],
            json!({ "server_prefix": "my_notes", "provider": "mcp_oauth_notes", "acts_as": "user" })
        );
        assert_eq!(act.as_ref(), Some(&open));
        assert_eq!(fixture.turns.lock()[0], open.turn);
    }

    /// A subagent's first turn asks for its grants before the control plane
    /// has its record (the shard reports it on the feed about a second
    /// later): the lookup asks again instead of giving up on the turn's
    /// GitHub tools (prod 2026-12-04 20:51Z).
    #[tokio::test]
    async fn a_grant_for_a_session_not_recorded_yet_is_asked_again() {
        let not_found = json!({ "error": { "kind": 3, "message": "Session not found" } });
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(
                CREDENTIAL_TOOL,
                json!({ "sequence": [not_found.clone(), not_found, { "ok": "svc-t0k" }] }),
            )],
        );
        let session = SessionId::new();
        fixture
            .executor
            .open_turns
            .lock()
            .insert(session, MessageId::new());
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let token = lookups
            .open_turn_mcp_token(session, "github", "mcp_oauth_github", "service")
            .await
            .unwrap();
        assert_eq!(token.as_deref(), Some("svc-t0k"));
        assert_eq!(
            fixture.asked.lock().len(),
            3,
            "asked until the record landed"
        );
    }

    /// Any other refusal is final: it is not the ship lag.
    #[tokio::test]
    async fn another_refusal_is_not_asked_again() {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(
                CREDENTIAL_TOOL,
                json!({ "error": { "kind": 3, "message": "Linked MCP server not found" } }),
            )],
        );
        let session = SessionId::new();
        fixture
            .executor
            .open_turns
            .lock()
            .insert(session, MessageId::new());
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let token = lookups
            .open_turn_mcp_token(session, "github", "mcp_oauth_github", "service")
            .await
            .unwrap();
        assert_eq!(token, None);
        assert_eq!(fixture.asked.lock().len(), 1);
    }

    /// A turn no person opened (a channel message, a trigger) still names
    /// its message, so the control plane finds the invocation an agent-acting
    /// grant resolves through, as for a v1 worker (2026-12-03: Housekeeping's
    /// GitHub server, acting as the service, got no token on v2).
    #[tokio::test]
    async fn an_mcp_grant_token_names_a_turn_no_person_opened() {
        let fixture = Fixture::new(
            CREDENTIALS,
            URL,
            &[(CREDENTIAL_TOOL, json!({ "ok": "svc-t0k" }))],
        );
        let session = SessionId::new();
        let message = MessageId::new();
        fixture.executor.open_turns.lock().insert(session, message);
        let lookups = super::super::org_lookups(Some(&fixture.material), session).unwrap();
        let token = lookups
            .open_turn_mcp_token(session, "github", "mcp_oauth_github", "service")
            .await
            .unwrap();
        assert_eq!(token.as_deref(), Some("svc-t0k"));
        let (_, _, act) = &fixture.asked.lock()[0];
        assert_eq!(act, &None, "no person is named");
        assert_eq!(
            fixture.turns.lock()[0].as_deref(),
            Some(message.uuid().to_string().as_str())
        );
    }
}

#[tokio::test]
async fn an_unreadable_runtime_policy_cannot_become_a_default_approval_or_search_answer() {
    let material = Arc::new(Material::default());
    let session = SessionId::new();
    let resolver = resolver(&material, session);
    material
        .policy_failed
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(resolver.get_tool_approval_policy(session).await.is_err());
    assert!(resolver.get_web_search_settings(session).await.is_err());
    let weak: Arc<dyn OrgMaterial> = material;
    assert!(
        super::org_grant(
            Some(Arc::downgrade(&weak)),
            &everruns_contracts::typed_id::OrgId::new()
        )
        .await
        .is_empty()
    );
}

#[tokio::test]
async fn a_sampled_discovery_input_does_not_borrow_a_newer_turn_actor() {
    use crate::cluster::controller_fixture::Fixture;
    use everruns_contracts::runtime::capabilities::injected::{
        CREDENTIAL_TOOL, CREDENTIALS, SessionActor,
    };
    use everruns_contracts::typed_id::MessageId;
    let fixture = Fixture::new(
        CREDENTIALS,
        "https://93.184.215.14/credentials",
        &[(CREDENTIAL_TOOL, json!({"ok":"frozen-token"}))],
    );
    let session = SessionId::new();
    let input = MessageId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(input, "original-person".into());
    fixture.executor.open.lock().insert(
        session,
        SessionActor {
            sub: "newer-person".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        },
    );
    let lookups = super::org_lookups(Some(&fixture.material), session).unwrap();
    assert_eq!(
        lookups
            .mcp_token_for_input(session, "notes", "notes_provider", "user", input)
            .await
            .unwrap()
            .as_deref(),
        Some("frozen-token")
    );
    let asked = fixture.asked.lock();
    assert_eq!(asked[0].2.as_ref().unwrap().sub, "original-person");
    assert_eq!(
        asked[0].2.as_ref().unwrap().turn,
        Some(input.uuid().to_string())
    );
}
