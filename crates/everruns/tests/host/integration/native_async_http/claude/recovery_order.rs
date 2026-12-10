//! Recovery preserves admitted conflict order, independent of provider ID sorting.
use super::*;

struct OrderedPeer {
    calls: AtomicUsize,
    fixture: Arc<Fixture>,
}
impl wiremock::Respond for OrderedPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        response(
            index,
            match index {
                0 => vec![
                    json!({"type":"tool_use","id":"z_slow","name":"slow_lookup","input":{}}),
                    json!({"type":"tool_use","id":"a_fast","name":"fast_lookup","input":{}}),
                ],
                1 => {
                    self.fixture.waiting.notify_one();
                    vec![
                        json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}}),
                    ]
                }
                2 => {
                    self.fixture.progress_received.notify_one();
                    vec![
                        json!({"type":"tool_use","id":"wait2","name":"wait","input":{"timeout_seconds":60}}),
                    ]
                }
                _ => {
                    let final_fast = body["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|m| m["content"].as_array().unwrap())
                        .any(|b| b["tool_use_id"] == "a_fast" && b["status"] != "running");
                    if final_fast {
                        vec![json!({"type":"text","text":"Recovered in order: 42, then 7."})]
                    } else {
                        vec![
                            json!({"type":"tool_use","id":format!("wait{index}"),"name":"wait","input":{"timeout_seconds":60}}),
                        ]
                    }
                }
            },
        )
    }
}

#[tokio::test]
async fn replacement_preserves_conflict_order_instead_of_sorting_provider_ids() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.conflict.store(true, Ordering::SeqCst);
    fixture.async_fast.store(true, Ordering::SeqCst);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(OrderedPeer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(4..=6)
        .mount(&server)
        .await;
    let journal = Arc::new(RuntimeJournal::default());
    let session = SessionId::new();
    let runtime =
        Arc::new(recovery_runtime(fixture.clone(), journal.clone(), &server, session).await);
    let owned = runtime.clone();
    let running = tokio::spawn(async move {
        owned
            .run_text_turn(session, "Run the ordered lookups")
            .await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.waiting.notified(),
    )
    .await
    .unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    assert_eq!(*fixture.order.lock().unwrap(), vec!["slow"]);
    for (owner, _) in journal.0.lock().await.values_mut() {
        *owner = None;
    }
    let release = async {
        fixture.progress_received.notified().await;
        fixture.release.notify_one();
    };
    let (turn, ()) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(
            runtime.resume_interrupted_turn(session, TurnSteering::new()),
            release
        )
    })
    .await
    .unwrap();
    assert!(turn.unwrap().success);
    assert_eq!(*fixture.order.lock().unwrap(), vec!["slow", "slow", "fast"]);
}
