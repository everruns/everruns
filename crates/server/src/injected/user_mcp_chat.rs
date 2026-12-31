//! The native personal-MCP management tools execute inside their owning CP.
//! Turn discovery is a separate generic hook; no session storage round trip is
//! needed merely to list the servers for a turn.
use super::hosted::{Calls, HostedService};
use super::knowledge_base::SessionCapabilityConfig;
use crate::domains::data_plane::calls::{Answer, USER_MCP_STORE};
use async_trait::async_trait;
use everruns_capabilities::capabilities::user_mcp::{
    UserMcpCallInvoker, UserMcpCapability, install_user_mcp_store,
};
use everruns_contracts::error_causes::{LogFault as _, WithCauses as _};
use everruns_contracts::runtime::capabilities::injected::SessionActor;
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::mcp::{
    UserMcpStoreCall, UserMcpStoreError, UserMcpStoreReply, UserMcpStoreResult,
};
use serde_json::{Value, json};
use std::sync::Arc;
pub(super) const NAME: &str = "user_mcp";
struct Store {
    calls: Calls,
    org: OrgId,
    session: SessionId,
    actor: Option<SessionActor>,
    turn: Option<String>,
}
#[async_trait]
impl UserMcpCallInvoker for Store {
    async fn invoke(
        &self,
        _input: Option<uuid::Uuid>,
        call: UserMcpStoreCall,
    ) -> UserMcpStoreResult<UserMcpStoreReply> {
        let turn = self.turn.as_deref().ok_or_else(|| {
            UserMcpStoreError::Unavailable("MCP management requires an admitted input turn".into())
        })?;
        // A Slack member has no console account, so the token names nobody.
        // The person is the one recorded for the turn; the store refuses a
        // turn without one.
        let mut params = json!({"session_id":self.session.to_string(),"call":call});
        super::hosted::bind_turn(&mut params, self.actor.as_ref(), Some(turn));
        let answer = match self.calls.answer(self.org, USER_MCP_STORE, params).await {
            Ok(Answer::Value(answer)) => answer,
            Ok(Answer::Error { message, .. }) => {
                return Err(UserMcpStoreError::Unavailable(message));
            }
            Err(error) => {
                tracing::warn!(error = %error.with_causes(),"personal MCP management failed");
                return Err(UserMcpStoreError::Unavailable(
                    "MCP management is unavailable right now".into(),
                ));
            }
        };
        if let Some(error) = answer.get("error") {
            return Err(serde_json::from_value(error.clone())
                .log_fault("read MCP management error")
                .map_err(|_| {
                    UserMcpStoreError::Internal("invalid MCP management error".into())
                })?);
        }
        serde_json::from_value(answer.get("ok").cloned().unwrap_or(Value::Null))
            .log_fault("read MCP management result")
            .map_err(|_| UserMcpStoreError::Internal("invalid MCP management result".into()))
    }
}
pub(super) fn service(
    base: &str,
    configs: Arc<dyn SessionCapabilityConfig>,
    calls: Calls,
) -> HostedService {
    HostedService::new(
        Arc::new(UserMcpCapability),
        base,
        configs,
        Arc::new(move |mut context, verified, org, session| {
            let actor = verified.claims.act.clone();
            let turn = actor
                .as_ref()
                .and_then(|actor| actor.turn.clone())
                .or_else(|| verified.claims.turn.clone());
            let input = turn
                .as_deref()
                .and_then(|turn| uuid::Uuid::parse_str(turn).ok());
            install_user_mcp_store(
                &mut context.extensions,
                Arc::new(Store {
                    calls: calls.clone(),
                    org,
                    session,
                    actor,
                    turn,
                }),
                input,
            );
            context
        }),
    )
}

/// Preserve only presentation selectors across compilation. Tool permission and
/// custom URL policy are re-derived from CP records for every management call.
pub(super) fn project(
    definition: &everruns_contracts::runtime::capabilities::injected::InjectedCapabilityDefinition,
    config: &Value,
) -> Value {
    let selector=config.get("_catalog_selector").cloned().unwrap_or_else(||json!({"manage":config.get("manage").cloned().unwrap_or(Value::Null),everruns_core::mcp::USER_MCP_CONNECT_SETTING:config.get(everruns_core::mcp::USER_MCP_CONNECT_SETTING).cloned().unwrap_or(Value::Null)}));
    let mut target = definition.to_declarative();
    target.system_prompt =
        everruns_capabilities::capabilities::user_mcp::prompt_for_config(&selector);
    let mut target = serde_json::to_value(target).unwrap_or_default();
    target["_catalog_selector"] = selector;
    target
}
