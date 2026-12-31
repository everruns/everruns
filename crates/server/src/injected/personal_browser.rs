//! Personal Browser, served by the control plane: it knows whose turn it is
//! and holds the connection to that person's machine
//! (`data_plane::personal_browser`). The tool's arguments name neither.
use super::hosted::{Calls, HostedService, bind_turn};
use super::knowledge_base::SessionCapabilityConfig;
use crate::domains::data_plane::calls::{Answer, PERSONAL_BROWSER};
use crate::domains::data_plane::personal_browser::CALL_TIMEOUT;
use async_trait::async_trait;
use everruns_capabilities::capabilities::personal_browser::{
    PersonalBrowserCall, PersonalBrowserCapability, PersonalBrowserExt, PersonalBrowserHost,
};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::personal_browser::BrowserAnswer;
use everruns_contracts::typed_id::{OrgId, SessionId};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

const UNAVAILABLE: &str = "The person's browser is unavailable right now.";

struct Host {
    calls: Calls,
    org: OrgId,
    session: SessionId,
    actor: Option<everruns_contracts::runtime::capabilities::injected::SessionActor>,
    turn: Option<String>,
}

#[async_trait]
impl PersonalBrowserHost for Host {
    async fn call(&self, call: PersonalBrowserCall) -> Result<BrowserAnswer, String> {
        let mut params = json!({ "session_id": self.session.to_string(), "call": call });
        bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
        match self.calls.answer(self.org, PERSONAL_BROWSER, params).await {
            Ok(Answer::Value(value)) => {
                serde_json::from_value(value).map_err(|_| UNAVAILABLE.to_string())
            }
            Ok(Answer::Error { message, .. }) => Err(message),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "personal browser call failed");
                Err(UNAVAILABLE.into())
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
        Arc::new(PersonalBrowserCapability),
        base_url,
        configs,
        Arc::new(move |context, verified, org, session| {
            context.with_extension(Arc::new(PersonalBrowserExt(Arc::new(Host {
                calls: calls.clone(),
                org,
                session,
                actor: verified.claims.act.clone(),
                turn: verified.claims.turn().map(str::to_owned),
            }))))
        }),
    )
    // Longer than the server waits, so the reason reaches the model.
    .with_tool_timeout(CALL_TIMEOUT + Duration::from_secs(15))
}
