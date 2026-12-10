//! A last-budget response cannot start work whose result cannot be delivered.
use super::*;
use everruns::{Agent, Anthropic, Engine, capability};

#[derive(capability::Deserialize, capability::JsonSchema)]
#[serde(crate = "everruns::capability::serde")]
#[schemars(crate = "everruns::capability::schemars")]
struct Input {}
struct Tick(Arc<AtomicUsize>);
#[capability::async_trait]
impl capability::Handler for Tick {
    type Input = Input;
    type Output = u32;
    type Error = capability::Error;
    fn name(&self) -> &str {
        "budget_tick"
    }
    fn description(&self) -> &str {
        "Increment an isolated test counter."
    }
    async fn execute(
        &self,
        _: Input,
        _: capability::Context,
    ) -> std::result::Result<u32, Self::Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(1)
    }
}

#[tokio::test]
async fn exhausted_response_budget_refuses_new_effects() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(response(
            0,
            vec![json!({"type":"tool_use","id":"tick","name":"budget_tick","input":{}})],
        ))
        .expect(1)
        .mount(&server)
        .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .provider(Anthropic::new("fixture").base_url(format!("{}/v1", server.uri())))
        .model("claude-sonnet-5-5")
        .instructions("Use budget_tick once.")
        .max_iterations(1)
        .capability(
            capability::Definition::new(
                "budget_fixture",
                "Budget fixture",
                "An isolated test counter.",
            )
            .tool(Tick(calls.clone())),
        )
        .capability(CapabilityRef::with_config(
            "native_async_tools",
            json!({"tools":{"budget_tick":null}}),
        ))
        .build()
        .unwrap();
    let turn = Engine::new()
        .create(agent)
        .run("Increment the counter.")
        .await
        .unwrap();
    assert!(
        !turn.success,
        "undelivered work must not be reported as successful: {turn:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "no side effect when no response budget remains"
    );
}

#[tokio::test]
async fn approval_workflows_are_refused_before_the_first_provider_request() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let agent = Agent::builder()
        .provider(Anthropic::new("fixture").base_url(format!("{}/v1", server.uri())))
        .model("claude-sonnet-5-5")
        .instructions("Use the counter only when authorized.")
        .capability(
            capability::Definition::new(
                "approval_fixture",
                "Approval fixture",
                "An isolated counter.",
            )
            .tool(Tick(calls.clone())),
        )
        .capability("tool_approval")
        .capability(CapabilityRef::with_config(
            "native_async_tools",
            json!({"tools":{"budget_tick":null}}),
        ))
        .build()
        .unwrap();
    let turn = Engine::new()
        .create(agent)
        .run("Run the counter")
        .await
        .unwrap();
    assert!(!turn.success, "{turn:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let requests: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|request| (request.method.to_string(), request.url.to_string()))
        .collect();
    assert!(
        requests.is_empty(),
        "{turn:?}; unexpected requests: {requests:?}"
    );
}
