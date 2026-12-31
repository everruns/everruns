//! Terminal effects have committed. Run user hooks, then configured listeners.
//! Recovery has no model phase, so it resolves the capability chain here.
use super::*;
use crate::capabilities::TurnEndContext;

impl<A: RuntimeHostAdapter> RuntimeSessionLifecycle<A> {
    pub async fn fire_turn_end_hooks(
        &self,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        turn_id: TurnId,
        success: bool,
    ) {
        let fallback;
        let configs = match &self.end_configs {
            Some(configs) => configs,
            None => {
                fallback = match lifecycle_configs(
                    &self.adapter,
                    self.org_id,
                    self.session_id,
                    harness_id,
                    agent_id,
                )
                .await
                {
                    Ok(configs) => configs,
                    Err(error) => {
                        warn!(session_id = %self.session_id, error = %error.with_causes(), "failed to resolve turn_end listeners");
                        return;
                    }
                };
                &fallback
            }
        };
        let registry = self.adapter.capability_registry();
        let specs = finalize_specs_from_configs(
            configs,
            &registry,
            self.adapter
                .session_services(self.org_id)
                .augmentor
                .as_deref(),
        );
        if !specs.is_empty() {
            let hooks = crate::lifecycle_hooks::build_turn_lifecycle_hooks(
                &specs,
                crate::user_hook_types::HookEvent::TurnEnd,
                self.adapter.bash_hook_dispatcher(self.org_id),
            );
            let ctx = crate::lifecycle_hooks::TurnHookContext {
                session_id: self.session_id,
                turn_id: Some(turn_id),
                org_id: org_public_id_from_internal(self.org_id).parse().ok(),
                agent_id: agent_id.map(|a| a.to_string()),
            };
            crate::lifecycle_hooks::run_turn_end_hooks(
                &hooks,
                &ctx,
                serde_json::json!({ "success": success }),
            )
            .await;
        }
        let context = TurnEndContext {
            session_id: self.session_id,
            turn_id,
            agent_id,
            success,
        };
        let hosted = self.adapter.background_services().turn_end_listener;
        for config in configs {
            let id = config.capability_id();
            let fallback;
            let listener = match registry.get(id).and_then(|c| c.turn_end_listener()) {
                Some(listener) => Some(listener),
                None => {
                    fallback = hosted.as_ref().and_then(|resolve| resolve(self.org_id, id));
                    fallback.as_deref()
                }
            };
            if let Some(listener) = listener
                && let Err(error) = listener.on_turn_end(context, config.config_value()).await
            {
                warn!(%turn_id, capability = id, error = %error.with_causes(), "turn_end listener failed");
            }
        }
    }
}
