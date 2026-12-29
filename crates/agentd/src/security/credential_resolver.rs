//! Runtime connection services over the declared credential MCP capability.
//!
//! Only credential operations cross this boundary. The capability URL and
//! signing authority come from the host; session and actor are signed claims.

use std::sync::Arc;

use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::capabilities::injected::CredentialCall;
use everruns_contracts::typed_id::SessionId;
use everruns_core::McpServerActsAs;
use everruns_core::connection_services::{
    GitHubAccess, McpResolvedCredential, ServiceApiKeyConnection, UserConnectionResolver,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::lookups::OrgLookups;

/// Secret-bearing replies never appear in decoding errors.
pub(crate) async fn call_secret<R: serde::de::DeserializeOwned>(
    lookups: &OrgLookups,
    operation: &str,
    call: CredentialCall,
    params: Value,
) -> Result<R> {
    match lookups.credential(call, params).await? {
        Ok(value) => serde_json::from_value(value)
            .map_err(|_| AgentLoopError::store(format!("{operation} returned unexpected shape"))),
        Err(error) if error.is_forbidden() => Err(AgentLoopError::refused(error.message)),
        Err(error) => Err(AgentLoopError::store(format!(
            "{operation}: {}",
            error.message
        ))),
    }
}

#[derive(Clone)]
pub(crate) struct McpConnections {
    lookups: OrgLookups,
    input_message_id: Option<Uuid>,
}

impl McpConnections {
    pub(crate) fn new(lookups: OrgLookups) -> Self {
        Self {
            lookups,
            input_message_id: None,
        }
    }

    fn session(&self, session: SessionId, provider: &str) -> Value {
        json!({
            "session_id": session.to_string(),
            "provider": provider,
            "input_message_id": self.input_message_id,
        })
    }
}

// Keep secret-bearing wire replies private, without Debug or Serialize.
#[derive(serde::Deserialize)]
struct GitHubToken {
    token: String,
    acted_as: McpServerActsAs,
    #[serde(default)]
    github_installation_scope: Option<everruns_contracts::runtime::GitHubInstallationScope>,
}

#[derive(serde::Deserialize)]
struct ServiceConnection {
    api_key: String,
    #[serde(default)]
    metadata: Option<Value>,
}

#[async_trait]
impl UserConnectionResolver for McpConnections {
    fn for_execution(&self, input: Uuid) -> Option<Arc<dyn UserConnectionResolver>> {
        Some(Arc::new(Self {
            input_message_id: Some(input),
            ..self.clone()
        }))
    }

    async fn get_connection_token(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<String>> {
        call_secret(
            &self.lookups,
            "Get connection token",
            CredentialCall::ConnectionToken,
            self.session(session, provider),
        )
        .await
    }

    /// Roles use the same signed exact-input identity as credential calls.
    /// The queried approver, when any, does not replace the turn's actor.
    async fn roles(
        &self,
        session: SessionId,
        request: everruns_contracts::roles::RolesQuery,
    ) -> Result<Option<everruns_contracts::roles::RolesResponse>> {
        call_secret(
            &self.lookups,
            "Roles",
            CredentialCall::Roles,
            json!({
                "session_id": session.to_string(),
                "input_message_id": self.input_message_id,
                "request": request,
            }),
        )
        .await
    }

    /// A person's yes, and whose grants count, are decided as the turn's
    /// person, like roles.
    async fn permissions(
        &self,
        session: SessionId,
        query: everruns_contracts::permissions::PermissionsQuery,
    ) -> Result<Option<everruns_contracts::permissions::PermissionsAnswer>> {
        call_secret(
            &self.lookups,
            "Permissions",
            CredentialCall::Permissions,
            json!({
                "session_id": session.to_string(),
                "input_message_id": self.input_message_id,
                "query": query,
            }),
        )
        .await
    }

    async fn get_github_token(
        &self,
        session: SessionId,
        access: &GitHubAccess,
    ) -> Result<Option<McpResolvedCredential>> {
        let token: Option<GitHubToken> = call_secret(
            &self.lookups,
            "Get GitHub token",
            CredentialCall::GithubToken,
            json!({
                "session_id": session.to_string(),
                "access": access,
                "input_message_id": self.input_message_id,
            }),
        )
        .await?;
        Ok(token.map(|token| McpResolvedCredential {
            token: token.token,
            acted_as: token.acted_as,
            github_installation_scope: token.github_installation_scope,
        }))
    }

    async fn get_service_api_key_connection(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<ServiceApiKeyConnection>> {
        let connection: Option<ServiceConnection> = call_secret(
            &self.lookups,
            "Get service connection",
            CredentialCall::ServiceApiKey,
            self.session(session, provider),
        )
        .await?;
        Ok(connection.map(|connection| ServiceApiKeyConnection {
            api_key: connection.api_key,
            metadata: connection.metadata,
        }))
    }
}

#[cfg(test)]
mod tests;
