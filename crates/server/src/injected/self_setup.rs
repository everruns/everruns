//! Self-setup, served by the control plane that owns the agent's record.
//! The verified token names the session, its organization and the person whose
//! message opened the turn; the tool's arguments name none of them.
use super::hosted::{Calls, HostedService, bind_turn};
use super::knowledge_base::SessionCapabilityConfig;
use crate::domains::data_plane::calls::{Answer, SELF_SETUP};
use async_trait::async_trait;
use everruns_capabilities::capabilities::self_setup::{
    Operation, SelfSetupCapability, SelfSetupExt, SelfSetupHost,
};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::{OrgId, SessionId};
use serde_json::{Value, json};
use std::sync::Arc;

struct Host {
    calls: Calls,
    org: OrgId,
    session: SessionId,
    actor: Option<everruns_contracts::runtime::capabilities::injected::SessionActor>,
    turn: Option<String>,
}

#[async_trait]
impl SelfSetupHost for Host {
    async fn call(&self, operation: Operation, arguments: Value) -> Result<Value, String> {
        let mut params = json!({
            "session_id": self.session.to_string(),
            "operation": operation.as_str(),
            "arguments": arguments,
        });
        bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
        match self.calls.answer(self.org, SELF_SETUP, params).await {
            Ok(Answer::Value(value)) => Ok(value),
            Ok(Answer::Error { message, .. }) => Err(message),
            Err(error) => {
                tracing::warn!(operation = operation.as_str(), error = %error.with_causes(), "self-setup failed");
                Err("Your setup is unavailable right now.".into())
            }
        }
    }
}

pub(super) fn service(
    base_url: &str,
    configs: Arc<dyn SessionCapabilityConfig>,
    calls: Calls,
) -> HostedService {
    HostedService::new(
        Arc::new(SelfSetupCapability),
        base_url,
        configs,
        Arc::new(move |mut context, verified, org, session| {
            context
                .extensions
                .insert(Arc::new(SelfSetupExt(Arc::new(Host {
                    calls: calls.clone(),
                    org,
                    session,
                    actor: verified.claims.act.clone(),
                    turn: verified.claims.turn().map(str::to_owned),
                }))));
            context
        }),
    )
}
