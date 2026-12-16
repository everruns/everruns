//! Runs a Reason activity on the native loop (with native async tools).

pub(crate) async fn execute_reason<A: crate::host::RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    input: crate::engine::ReasonInput,
    assembled: crate::AssembledTurnContext,
    atom: crate::engine::ReasonAtom,
    #[cfg(not(target_arch = "wasm32"))] step: Option<super::async_results::Step<'_>>,
) -> everruns_contracts::error::Result<crate::engine::ReasonResult> {
    // Background provider calls re-attach after a restart and stop on an
    // explicit turn cancel (EVE-1134).
    let atom = atom.with_background_call(crate::host::background_call::context(
        adapter,
        org_id,
        input.context.session_id,
        input.context.turn_id,
    ));
    if !assembled.model.driver.uses_async_tool_results()
        && assembled.messages.iter().any(|message| {
            message
                .metadata
                .as_ref()
                .is_some_and(|m| m.contains_key("everruns.async_tools_turn"))
        })
    {
        return Err(everruns_contracts::error::AgentLoopError::config(
            "retained async history requires its original provider and model",
        ));
    }
    if assembled.model.driver.uses_async_tool_results() {
        #[cfg(target_arch = "wasm32")]
        {
            let registry = adapter.capability_registry();
            let requested = assembled
                .snapshot
                .capabilities
                .iter()
                .any(|c| c.id() == "native_async_tools")
                || assembled.resolved_capability_configs.iter().any(|config| {
                    registry
                        .get(config.id())
                        .and_then(|capability| capability.native_async_tools(config.config_value()))
                        .is_some()
                });
            let retained = assembled.messages.iter().any(|message| {
                message
                    .metadata
                    .as_ref()
                    .is_some_and(|m| m.contains_key("everruns.async_tools_turn"))
            });
            if requested || retained {
                return Err(everruns_contracts::error::AgentLoopError::config(
                    "Messages async tool execution is currently qualified for native hosts only",
                ));
            }
            return atom.execute_with_assembled_context(input, assembled).await;
        }
        #[cfg(not(target_arch = "wasm32"))]
        return Box::pin(crate::host::async_results::reason(
            step, adapter, input, assembled, atom,
        ))
        .await;
    }
    crate::host::native_async::execute_reason(adapter, org_id, input, assembled, atom).await
}
