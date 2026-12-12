//! Typed runtime service through the authenticated CP router and generic store.
use super::*;
use everruns_contracts::runtime::mcp_saved_scripts::{SavedScriptsRequest, SavedScriptsResponse};
use everruns_contracts::runtime::saved_scripts::{SavedScript, SavedScriptStore};
use everruns_core::mcp::saved_scripts::{McpSavedScripts, SavedScriptsTransport};

fn script() -> SavedScript {
    SavedScript {
        name: "hello".into(),
        description: "Print hello".into(),
        body: "echo hello".into(),
        input_schema: None,
    }
}

struct ScriptCalls {
    org: OrgId,
    session: SessionId,
    asked: parking_lot::Mutex<Vec<(&'static str, Value)>>,
}
#[async_trait]
impl hosted::CallRunner for ScriptCalls {
    async fn answer(
        &self,
        org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        use crate::domains::data_plane::calls::{AGENT_SCRIPT_SAVE, AGENT_SCRIPTS, Answer};
        assert_eq!(org, self.org);
        assert_eq!(params["session_id"], self.session.to_string());
        self.asked.lock().push((call.name, params.clone()));
        Ok(match call.name {
            AGENT_SCRIPTS => {
                assert!(params.get("acting_user").is_none());
                assert!(params.get("input_message_id").is_none());
                Answer::Value(json!([script()]))
            }
            AGENT_SCRIPT_SAVE if params["acting_user"] == "manager" => {
                Answer::Value(json!(script()))
            }
            AGENT_SCRIPT_SAVE => Answer::Error {
                kind: 2,
                message: "Management authority revoked".into(),
            },
            _ => panic!("runtime service tunneled an unrelated command"),
        })
    }
}

struct RemoteScripts {
    signer: Arc<SessionTokenSigner>,
    org: OrgId,
    session: SessionId,
    router: Router,
    definition: InjectedCapabilityDefinition,
    actor: &'static str,
}
#[async_trait]
impl SavedScriptsTransport for RemoteScripts {
    async fn request(
        &self,
        input: Option<uuid::Uuid>,
        request: SavedScriptsRequest,
    ) -> Result<SavedScriptsResponse, String> {
        let client = McpClient::new(
            Arc::new(RouterEgress {
                router: self.router.clone(),
            }),
            Arc::new(SessionTokenAuthProvider::new(
                Arc::new(NoAuthProvider),
                Arc::new(Acting {
                    signer: self.signer.clone(),
                    org: self.org,
                    actor: input.map(|input| {
                        everruns_contracts::runtime::capabilities::injected::SessionActor {
                            sub: self.actor.into(),
                            turn: Some(input.to_string()),
                        }
                    }),
                    turn: input.map(|input| input.to_string()),
                }),
            )),
        )
        .for_session(self.session.uuid());
        client
            .saved_scripts(&connection(&self.definition), &request)
            .await
            .map_err(|error| error.to_string())
    }
}

#[tokio::test]
async fn saved_script_runtime_service_keeps_signed_authority_and_policy_errors() {
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let called = Arc::new(ScriptCalls {
        org,
        session,
        asked: Default::default(),
    });
    capabilities.calls().bind(called.clone());
    let service = super::super::saved_scripts::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities.definitions().remove(0);
    assert!(definition.capability.runtime_services.saved_scripts);
    assert_eq!(
        definition.attach,
        everruns_contracts::runtime::capabilities::injected::InjectedAttach::Always
    );
    let mut package = json!({"capabilities":[]});
    attach(&mut package, std::slice::from_ref(&definition));
    assert_eq!(
        package["capabilities"][0]["config"]["runtime_services"]["saved_scripts"],
        true
    );
    definition.validate().unwrap();
    let router = routes(Arc::new(capabilities), "/v1");
    let store = |actor| {
        McpSavedScripts::new(Arc::new(RemoteScripts {
            signer: signer.clone(),
            org,
            session,
            router: router.clone(),
            definition: definition.clone(),
            actor,
        }))
    };
    let scripts = store("manager");
    assert_eq!(
        scripts.list().await.unwrap(),
        vec![script()],
        "an unattended script turn can retrieve its script without a model"
    );
    assert!(scripts.save(script()).await.is_err());
    assert_eq!(
        called.asked.lock().len(),
        1,
        "unbound saves never reach the policy handler"
    );
    let input = uuid::Uuid::new_v4();
    assert_eq!(
        scripts
            .for_execution(input)
            .unwrap()
            .save(script())
            .await
            .unwrap(),
        script()
    );
    let params = called.asked.lock()[1].1.clone();
    assert_eq!(params["input_message_id"], input.to_string());
    assert_eq!(params["acting_user"], "manager");
    assert!(params.get("agent_id").is_none());
    let denied = store("revoked")
        .for_execution(input)
        .unwrap()
        .save(script())
        .await
        .unwrap_err();
    assert!(denied.contains("Management authority revoked"), "{denied}");

    // This service exports no model tools and cannot execute the old general
    // platform command method even with a valid service-scoped token.
    let client = McpClient::new(
        Arc::new(RouterEgress {
            router: router.clone(),
        }),
        Arc::new(SessionTokenAuthProvider::new(
            Arc::new(NoAuthProvider),
            Arc::new(Acting {
                signer,
                org,
                actor: None,
                turn: None,
            }),
        )),
    )
    .for_session(session.uuid());
    assert!(
        client
            .discover(&connection(&definition))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        client
            .call(
                &connection(&definition),
                "platform_command",
                json!({"operation":"execute","arguments":{}}),
                None
            )
            .await
            .is_err()
    );
}
