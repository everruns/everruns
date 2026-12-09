//! Actual signed MCP transport, same tools and canonical Platform dispatcher.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
struct Config {
    org: OrgId,
    session: SessionId,
    surface: &'static str,
    enabled: Arc<AtomicBool>,
    requested: Arc<parking_lot::Mutex<Vec<Vec<String>>>>,
}
#[async_trait]
impl SessionCapabilityConfig for Config {
    async fn config(
        &self,
        org: OrgId,
        session: SessionId,
        ids: &[&str],
    ) -> anyhow::Result<Option<Value>> {
        assert!(
            ids == ["injected:platform_chat", "platform"] || ids == ["injected:platform_chat"],
            "unexpected capability query: {ids:?}"
        );
        self.requested
            .lock()
            .push(ids.iter().map(|id| (*id).to_owned()).collect());
        Ok(
            (self.enabled.load(Ordering::SeqCst) && org == self.org && session == self.session)
                .then(|| json!({"surface":self.surface})),
        )
    }
}
struct Commands {
    org: OrgId,
    session: SessionId,
    asked: parking_lot::Mutex<Vec<Value>>,
}
#[async_trait]
impl hosted::CallRunner for Commands {
    async fn answer(
        &self,
        org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        assert_eq!(org, self.org);
        assert_eq!(
            call.name,
            crate::domains::data_plane::calls::PLATFORM_COMMAND
        );
        assert_eq!(params["session_id"], self.session.to_string());
        self.asked.lock().push(params.clone());
        Ok(if params["acting_user"] == "revoked" {
            crate::domains::data_plane::calls::Answer::Error {
                kind: 2,
                message: "Management authority revoked".into(),
            }
        } else {
            crate::domains::data_plane::calls::Answer::Value(json!("canonical Platform result"))
        })
    }
}
#[tokio::test]
async fn platform_surface_parity_and_runtime_cli_keep_verified_turn_authority() {
    for surface in ["default", "native", "shell"] {
        let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
        let verifier =
            SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()])
                .unwrap();
        let org = OrgId::new();
        let session = SessionId::new();
        let input = uuid::Uuid::new_v4();
        let enabled = Arc::new(AtomicBool::new(true));
        let requested = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let caps = InjectedCapabilities::new(BASE_URL, Some(verifier));
        let called = Arc::new(Commands {
            org,
            session,
            asked: Default::default(),
        });
        caps.calls().bind(called.clone());
        let service = super::super::platform_chat::service(
            BASE_URL,
            Arc::new(Config {
                org,
                session,
                surface,
                enabled: enabled.clone(),
                requested: requested.clone(),
            }),
            caps.calls(),
        );
        let caps = caps.register(Arc::new(service));
        let definition = caps.definitions().remove(0);
        definition.validate().unwrap();
        let mut package =
            json!({"capabilities":[{"ref":"injected:platform_chat","config":{"surface":surface}}]});
        attach(&mut package, std::slice::from_ref(&definition));
        let projected = package.clone();
        attach(&mut package, std::slice::from_ref(&definition));
        assert_eq!(
            projected, package,
            "repeated controller attachment must preserve the selected surface"
        );
        let router = routes(Arc::new(caps), "/v1");
        let client = |actor: Option<&str>| {
            McpClient::new(
                Arc::new(RouterEgress {
                    router: router.clone(),
                }),
                Arc::new(SessionTokenAuthProvider::new(
                    Arc::new(NoAuthProvider),
                    Arc::new(Acting {
                        signer: signer.clone(),
                        org,
                        actor: actor.map(|actor| {
                            everruns_contracts::runtime::capabilities::injected::SessionActor {
                                sub: actor.into(),
                                turn: Some(input.to_string()),
                            }
                        }),
                        turn: None,
                    }),
                )),
            )
            .for_session(session.uuid())
        };
        let connection = connection(&definition);
        let specs = client(Some("member")).discover(&connection).await.unwrap();
        assert_eq!(
            requested.lock().last().unwrap(),
            &["injected:platform_chat", "platform"],
            "tool discovery retains the native Platform capability alias"
        );
        let execute = specs.iter().find(|tool| tool.name == "execute").unwrap();
        assert_eq!(
            execute.meta.as_ref().unwrap()["io.everruns/cli"]["root"],
            "everruns"
        );
        assert_eq!(
            execute
                .meta
                .as_ref()
                .unwrap()
                .get("io.everruns/runtime_only")
                .and_then(Value::as_bool),
            (surface != "default").then_some(true)
        );
        assert_eq!(
            specs.iter().any(|tool| tool.name.starts_with("platform_")),
            surface == "native"
        );
        assert_eq!(
            specs.iter().any(|tool| tool.name == "discover"),
            surface == "default"
        );
        let result = client(Some("member"))
            .call(
                &connection,
                "execute",
                json!({"commands":"everruns agents list"}),
                None,
            )
            .await
            .unwrap();
        assert!(!result.is_error);
        let params = called.asked.lock()[0].clone();
        assert_eq!(params["acting_user"], "member");
        assert_eq!(params["input_message_id"], input.to_string());
        assert_eq!(params["operation"], "execute");
        assert!(params.get("org_id").is_none());
        let before = called.asked.lock().len();
        let _ = client(None)
            .call(
                &connection,
                "execute",
                json!({"commands":"everruns agents list"}),
                None,
            )
            .await;
        assert_eq!(
            called.asked.lock().len(),
            before,
            "unattended turns cannot impersonate a person"
        );
        assert!(
            client(Some("member"))
                .call(
                    &connection,
                    "platform_command",
                    json!({"operation":"session_ops"}),
                    None
                )
                .await
                .is_err()
        );
        let refusal = client(Some("revoked"))
            .call(
                &connection,
                "execute",
                json!({"commands":"everruns agents list"}),
                None,
            )
            .await
            .unwrap();
        assert!(refusal.is_error);
        assert!(
            serde_json::to_string(&refusal)
                .unwrap()
                .contains("Management authority revoked")
        );
        if !definition
            .capability
            .runtime_services
            .read_only_files
            .is_empty()
        {
            let listing = client(None)
                .files(&connection, "everruns/files/list", json!({"path":"/docs"}))
                .await
                .unwrap();
            assert!(listing.as_array().is_some());
            assert_eq!(
                requested.lock().last().unwrap(),
                &["injected:platform_chat"],
                "runtime docs require the injected Platform capability itself"
            );
            assert!(
                client(Some("member"))
                    .files(
                        &connection,
                        "everruns/files/write",
                        json!({"path":"/docs/hack","content":"overwrite"})
                    )
                    .await
                    .is_err()
            );
        }
        enabled.store(false, Ordering::SeqCst);
        assert!(
            client(Some("member"))
                .call(
                    &connection,
                    "execute",
                    json!({"commands":"everruns agents list"}),
                    None
                )
                .await
                .is_err()
        );
    }
}
