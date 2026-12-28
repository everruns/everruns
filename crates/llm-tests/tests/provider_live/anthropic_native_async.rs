//! Funded acceptance through the public Framework and its session authority.
use everruns::{
    Agent, Anthropic, CapabilityRef, Engine, ReasoningEffort, SessionEventKind, capability,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[derive(Default)]
struct Fixture {
    started: Notify,
    release: Notify,
    calls: AtomicUsize,
}

#[derive(capability::Deserialize, capability::JsonSchema)]
#[serde(crate = "everruns::capability::serde")]
#[schemars(crate = "everruns::capability::schemars")]
struct Input {}

#[derive(capability::Serialize, capability::JsonSchema)]
#[serde(crate = "everruns::capability::serde")]
#[schemars(crate = "everruns::capability::schemars")]
struct Output {
    number: u32,
}

struct DelayedNumber(Arc<Fixture>);
#[capability::async_trait]
impl capability::Handler for DelayedNumber {
    type Input = Input;
    type Output = Output;
    type Error = capability::Error;
    fn name(&self) -> &str {
        "delayed_number"
    }
    fn description(&self) -> &str {
        "Read the test fixture's number. May take minutes. Call once."
    }
    fn hints(&self) -> capability::Hints {
        capability::Hints::default().readonly(true)
    }
    async fn execute(&self, _: Input, context: capability::Context) -> Result<Output, Self::Error> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        context
            .progress("Reading the fixture; still running.")
            .await;
        self.0.started.notify_one();
        self.0.release.notified().await;
        Ok(Output { number: 47391 })
    }
}

#[test]
fn native_claude_async_framework_live() {
    crate::live(async move {
        let mut provider = Anthropic::from_env().unwrap();
        if let Ok(url) = std::env::var("EVERRUNS_LIVE_ANTHROPIC_BASE_URL") {
            provider = provider.base_url(url);
        }
        let fixture = Arc::new(Fixture::default());
        let agent = Agent::builder()
        .provider(provider)
        .model("claude-sonnet-5-5")
        .reasoning_effort(ReasoningEffort::Low)
        .max_iterations(20)
        .instructions("Call delayed_number exactly once. While it runs, answer any new user question immediately, then wait for the result. Do not invent its result. For a quick arithmetic question, say QUICK_ANSWER=<number>. After receiving the completed tool result, say FIXTURE_NUMBER=<number>.")
        .capability(capability::Definition::new("fixture_number", "Fixture", "Read an isolated acceptance fixture.").tool(DelayedNumber(fixture.clone())))
        .capability(CapabilityRef::with_config("native_async_tools", capability::serde_json::json!({"tools":{"delayed_number":null}})))
        .build().unwrap();
        let session = Engine::new().create(agent);
        let mut events = session.events();
        let steer = async {
            fixture.started.notified().await;
            session
                .send("Quick question while that lookup runs: what is 7 + 5?")
                .await
                .unwrap();
            let mut text = String::new();
            let mut original = None;
            let mut answered = false;
            let mut progress = false;
            loop {
                let event = events.recv().await.unwrap().expect("live event stream");
                match &event.kind {
                    SessionEventKind::ToolStarted {
                        tool_call_id,
                        tool_name,
                    } if tool_name == "delayed_number" => {
                        assert!(
                            original.replace(tool_call_id.clone()).is_none(),
                            "fixture runs once"
                        );
                    }
                    SessionEventKind::ToolProgress { tool_name, .. }
                        if tool_name == "delayed_number" =>
                    {
                        progress = true
                    }
                    SessionEventKind::TextDelta { delta } => text.push_str(delta),
                    SessionEventKind::MessageSent { text: sent, .. } => text.push_str(sent),
                    SessionEventKind::ToolCompleted {
                        tool_call_id,
                        tool_name,
                        success,
                    } if tool_name == "delayed_number" => {
                        return (
                            tool_call_id.clone(),
                            *success,
                            event.canonical_json()["data"]["status"].clone(),
                            event.canonical_json()["data"]["error"].clone(),
                            answered,
                            progress,
                            text,
                            original,
                        );
                    }
                    _ => {}
                }
                // The answer may be phrased or formatted differently by a live model.
                if !answered
                    && text
                        .split(|character: char| !character.is_ascii_digit())
                        .any(|number| number == "12")
                {
                    answered = true;
                    fixture.release.notify_one();
                }
            }
        };
        let run = session.run("Read the fixture number and report its value.");
        tokio::pin!(run);
        tokio::pin!(steer);
        let (turn, completion) = tokio::time::timeout(std::time::Duration::from_secs(120), async {
            tokio::select! {
                biased;
                completion = &mut steer => (run.await, completion),
                turn = &mut run => panic!("turn ended before steering completed: {turn:?}"),
            }
        })
        .await
        .expect("bounded live acceptance");
        let (original, completed, status, error, answered, progress, text, started_id) = completion;
        let turn = turn.unwrap_or_else(|failure| {
        panic!("turn failed after tool completion: {failure:?}; tool status={status}, error={error}, answered={answered}, observed_text={text:?}")
    });
        assert!(
            turn.success,
            "{turn:?}; tool status={status}, error={error}, answered={answered}, observed_text={text:?}"
        );
        assert!(
            completed,
            "tool completion: status={status}, error={error}, answered={answered}, observed_text={text:?}"
        );
        assert!(answered, "answer must precede fixture completion");
        assert_eq!(started_id.as_deref(), Some(original.as_str()));
        assert!(progress, "the fixture reported progress");
        assert!(turn.response.contains("47391"), "{turn:?}");
        assert!(turn.iterations >= 2);
        assert!(turn.tool_calls >= 1);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        println!(
            "Claude Sonnet 5.5 accepted running/progress, answered QUICK_ANSWER=12 before release, then delivered {original}: {} ({} requests, {} tool calls)",
            turn.response, turn.iterations, turn.tool_calls
        );
    })
}
