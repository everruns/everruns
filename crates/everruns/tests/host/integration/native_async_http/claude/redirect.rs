//! Redirected queued work cannot start after the reason boundary consumes input.
use super::*;

struct RedirectPeer {
    calls: AtomicUsize,
    fixture: Arc<Fixture>,
}
impl wiremock::Respond for RedirectPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let content = match index {
            0 => vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
            1 => vec![json!({"type":"tool_use","id":"queued","name":"fast_lookup","input":{}})],
            2 => {
                self.fixture.waiting.notify_one();
                vec![
                    json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}}),
                ]
            }
            3 => {
                assert!(body.to_string().contains("Redirect the queued lookup"));
                self.fixture.answered.notify_one();
                vec![
                    json!({"type":"text","text":"I will stop the queued lookup. The quick answer is 7."}),
                ]
            }
            _ => {
                let ended = body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|m| m["content"].as_array().unwrap())
                    .any(|b| b["tool_use_id"] == "queued" && b["status"] != "running");
                if ended && body.to_string().contains("42") {
                    vec![
                        json!({"type":"text","text":"The running lookup finished with 42; the queued lookup did not run."}),
                    ]
                } else {
                    vec![
                        json!({"type":"tool_use","id":format!("wait{index}"),"name":"wait","input":{"timeout_seconds":60}}),
                    ]
                }
            }
        };
        response(index, content)
    }
}

#[tokio::test]
async fn explicit_redirect_survives_consumption_while_an_older_call_waits_for_its_class() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.conflict.store(true, Ordering::SeqCst);
    fixture.async_fast.store(true, Ordering::SeqCst);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(RedirectPeer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(5..=7)
        .mount(&server)
        .await;
    let session = SessionId::new();
    let runtime = recovery_runtime(
        fixture.clone(),
        Arc::new(RuntimeJournal::default()),
        &server,
        session,
    )
    .await;
    let steering = TurnSteering::new();
    let turn = TurnId::new();
    let steer = async {
        fixture.waiting.notified().await;
        steering
            .try_redirect(
                AcceptedTurnInput::new(everruns_core::InputMessage::user(
                    "Redirect the queued lookup and answer a quick question.",
                )),
                turn,
            )
            .unwrap();
        fixture.answered.notified().await;
        fixture.release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(
            runtime.run_steerable_turn(
                session,
                AcceptedTurnInput::new(everruns_core::InputMessage::user("Start the lookups")),
                turn,
                steering.clone()
            ),
            steer
        )
    })
    .await
    .unwrap();
    let result = result.unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.response.contains("42"));
    assert_eq!(
        fixture.slow_calls.load(Ordering::SeqCst),
        1,
        "admitted work continues"
    );
    assert_eq!(
        fixture.fast_calls.load(Ordering::SeqCst),
        0,
        "redirected queued work must never start"
    );
}
