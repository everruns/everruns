//! Runs a Reason activity on the native loop (with native async tools).

pub(crate) async fn execute_reason<A: crate::host::RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    input: crate::engine::ReasonInput,
    assembled: crate::AssembledTurnContext,
    atom: crate::engine::ReasonAtom,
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
        return Box::pin(crate::host::async_results::reason(
            adapter, input, assembled, atom,
        ))
        .await;
    }
    crate::host::native_async::execute_reason(adapter, org_id, input, assembled, atom).await
}
