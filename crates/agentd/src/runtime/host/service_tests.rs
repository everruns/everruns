use super::*;
use everruns_contracts::runtime::connection_services::{
    DecisionModelBinding, DecisionModelExecutor, DecisionModelExecutorExt,
};
use everruns_contracts::runtime::tool_context::{ToolContext, ToolContextExtensions};
use everruns_contracts::runtime::{DecisionOutcome, DecisionRequest};
use everruns_contracts::typed_id::SessionId;
use everruns_core::host::HostBackends;

struct Executor;
#[async_trait::async_trait]
impl DecisionModelExecutor for Executor {
    async fn evaluate(
        &self,
        _: DecisionModelBinding,
        _: DecisionRequest,
        _: &ToolContext,
    ) -> everruns_contracts::error::Result<DecisionOutcome> {
        Err(everruns_contracts::error::AgentLoopError::tool(
            "fixture executor",
        ))
    }
}
struct Marker;

#[test]
fn explicit_decision_executor_and_other_extensions_survive_host_composition() {
    let explicit: Arc<dyn DecisionModelExecutor> = Arc::new(Executor);
    let configured: Arc<dyn DecisionModelExecutor> = Arc::new(Executor);
    let captured = explicit.clone();
    let session = SessionId::new();
    let backends =
        HostBackends::in_memory().with_tool_context_extensions_factory(Arc::new(move |org, id| {
            assert_eq!((org, id), (73, session));
            let mut extensions = ToolContextExtensions::default();
            extensions.insert(Arc::new(Marker));
            extensions.insert(Arc::new(DecisionModelExecutorExt(captured.clone())));
            extensions
        }));
    let backends = attach_decision_executor(backends, Some(&configured));
    let extensions = backends.tool_context_extensions_factory.expect("factory")(73, session);
    assert!(extensions.get::<Marker>().is_some());
    assert!(Arc::ptr_eq(
        &extensions
            .get::<DecisionModelExecutorExt>()
            .expect("executor")
            .0,
        &explicit
    ));
}

#[test]
fn configured_executor_replaces_the_generic_default() {
    // Plain agentd releases provider leases and runs decision models itself
    // (the TypeSafe-bound executor); an embedder may replace either.
    let generic = StandardHost::new();
    assert!(generic.lease_cleanup().is_some());
    assert!(generic.decision_model_executor().is_some());
    let backends = attach_decision_executor(HostBackends::in_memory(), None);
    assert!(backends.tool_context_extensions_factory.is_none());
    let executor: Arc<dyn DecisionModelExecutor> = Arc::new(Executor);
    let host = generic.with_decision_model_executor(executor.clone());
    let host = crate::capabilities::capability_catalog::CatalogHost {
        inner: Arc::new(host),
        catalog: Arc::new(
            serde_json::from_value(serde_json::json!({"version":1})).expect("catalog"),
        ),
    };
    let selected = host
        .decision_model_executor()
        .expect("wrapper preserves executor");
    let backends = attach_decision_executor(HostBackends::in_memory(), Some(&selected));
    let extensions =
        backends.tool_context_extensions_factory.expect("factory")(1, SessionId::new());
    assert!(Arc::ptr_eq(
        &extensions
            .get::<DecisionModelExecutorExt>()
            .expect("executor")
            .0,
        &executor
    ));
}
