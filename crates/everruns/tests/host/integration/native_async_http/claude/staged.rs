//! A staged receipt restores its canonical response, usage and effects once.
use super::*;
use everruns_contracts::native_async::NativeAsyncCheckpoint;
use everruns_core::native_async_store::{NativeAsyncLease, NativeAsyncStore};

struct StagedReceipt {
    inner: RuntimeJournal,
    pause: AtomicBool,
    staged: Notify,
    after_canonical: bool,
}
#[async_trait]
impl NativeAsyncStore for StagedReceipt {
    async fn acquire(&self, lease: NativeAsyncLease) -> Result<NativeAsyncCheckpoint> {
        self.inner.acquire(lease).await
    }
    async fn load(&self, lease: NativeAsyncLease) -> Result<NativeAsyncCheckpoint> {
        self.inner.load(lease).await
    }
    async fn renew(&self, lease: NativeAsyncLease) -> Result<()> {
        self.inner.renew(lease).await
    }
    async fn release(&self, lease: NativeAsyncLease) -> Result<()> {
        self.inner.release(lease).await
    }
    async fn save(&self, lease: NativeAsyncLease, state: &NativeAsyncCheckpoint) -> Result<()> {
        self.inner.save(lease, state).await?;
        if state.tool_results.as_ref().is_some_and(|s| {
            s["last_result"].is_object() && s["staged_message"].is_object() != self.after_canonical
        }) && self.pause.swap(false, Ordering::SeqCst)
        {
            self.staged.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

struct ReceiptPeer(AtomicUsize);
impl wiremock::Respond for ReceiptPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.0.fetch_add(1, Ordering::SeqCst);
        if index == 0 {
            response(
                0,
                vec![json!({"type":"tool_use","id":"fast","name":"fast_lookup","input":{}})],
            )
        } else {
            assert_eq!(index, 1);
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert!(body.to_string().contains("7"));
            response(
                1,
                vec![json!({"type":"text","text":"The lookup returned 7."})],
            )
        }
    }
}

#[tokio::test]
async fn replacement_before_canonical_output_preserves_receipt_usage_and_single_execution() {
    receipt_recovery(false, 20).await;
}

#[tokio::test]
async fn replaying_a_committed_receipt_does_not_spend_the_remaining_response_budget() {
    receipt_recovery(true, 2).await;
}

async fn receipt_recovery(after_canonical: bool, max_iterations: usize) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ReceiptPeer(AtomicUsize::new(0)))
        .expect(2)
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    let journal = Arc::new(StagedReceipt {
        inner: RuntimeJournal::default(),
        pause: AtomicBool::new(true),
        staged: Notify::new(),
        after_canonical,
    });
    let session = SessionId::new();
    let runtime = Arc::new(
        recovery_runtime_with_limit(
            fixture.clone(),
            journal.clone(),
            &server,
            session,
            max_iterations,
        )
        .await,
    );
    let owned = runtime.clone();
    let running =
        tokio::spawn(async move { owned.run_text_turn(session, "Run the fast lookup").await });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        journal.staged.notified(),
    )
    .await
    .unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 0);
    for (owner, _) in journal.inner.0.lock().await.values_mut() {
        *owner = None;
    }
    let turn = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        runtime.resume_interrupted_turn(session, TurnSteering::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(turn.success, "{turn:?}");
    assert!(turn.response.contains("7"), "{turn:?}");
    // The activation returns only newly charged responses; the fold below
    // verifies the complete logical turn, including the accepted receipt.
    assert_eq!(turn.iterations, if after_canonical { 1 } else { 2 });
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    let events = runtime.events().await.unwrap();
    let fold = everruns_core::host::TurnLogFold::from_events(
        events
            .into_iter()
            .filter(|e| !matches!(&e.data, everruns_core::events::EventData::TurnCompleted(_))),
    )
    .unwrap();
    assert_eq!(fold.reasons(), 2);
    assert_eq!(fold.tool_call_count(), 1);
    assert_eq!(fold.usage().unwrap().input_tokens, 20);
    assert_eq!(fold.usage().unwrap().output_tokens, 10);
}
