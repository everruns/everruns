//! A terminal Act event survives a lost protocol-checkpoint acknowledgement.
use super::*;
use everruns_contracts::native_async::NativeAsyncCheckpoint;
use everruns_core::native_async_store::{NativeAsyncLease, NativeAsyncStore};

struct LostCheckpoint {
    inner: RuntimeJournal,
    fail: AtomicBool,
}
#[async_trait]
impl NativeAsyncStore for LostCheckpoint {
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
        if state
            .tool_results
            .as_ref()
            .is_some_and(|state| state["calls"]["slow"]["terminal"] == true)
            && self.fail.swap(false, Ordering::SeqCst)
        {
            return Err(everruns_contracts::AgentLoopError::store(
                "injected terminal checkpoint failure",
            ));
        }
        self.inner.save(lease, state).await
    }
}

#[tokio::test]
async fn canonical_completion_reconciles_a_failed_terminal_checkpoint_without_reexecution() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(RecoveryPeer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(4)
        .mount(&server)
        .await;
    let journal = Arc::new(LostCheckpoint {
        inner: RuntimeJournal::default(),
        fail: AtomicBool::new(true),
    });
    let session = SessionId::new();
    let runtime = recovery_runtime(fixture.clone(), journal.clone(), &server, session).await;
    let release = async {
        fixture.waiting.notified().await;
        fixture.release.notify_one();
    };
    let (failed, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(runtime.run_text_turn(session, "Start the lookup"), release)
    })
    .await
    .unwrap();
    assert!(
        failed
            .unwrap_err()
            .to_string()
            .contains("injected terminal checkpoint failure")
    );
    assert_eq!(
        runtime
            .messages(session)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.tool_call_id() == Some("slow"))
            .count(),
        1,
        "canonical output must exist before the terminal checkpoint write"
    );
    let recovered = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        runtime.resume_interrupted_turn(session, TurnSteering::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(recovered.success, "{recovered:?}");
    assert!(recovered.response.contains("42"));
    assert_eq!(
        fixture.slow_calls.load(Ordering::SeqCst),
        1,
        "reuse committed result instead of re-running work"
    );
    assert_eq!(
        runtime
            .messages(session)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.tool_call_id() == Some("slow"))
            .count(),
        1,
        "one terminal result survives recovery"
    );
    assert!(
        journal
            .inner
            .0
            .lock()
            .await
            .values()
            .all(|(owner, state)| owner.is_none() && state.can_complete())
    );
}
