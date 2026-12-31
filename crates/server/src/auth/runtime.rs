//! Consumer self-service authority, separate from management authentication.
use super::middleware::{AuthError, AuthUser};
use super::{AuthState, ResolvedOrg};
use axum::{
    extract::{FromRef, FromRequestParts},
    http::{header, request::Parts},
};
use base64::Engine;
use everruns_contracts::error_causes::LogFault as _;
use everruns_contracts::typed_id::ActorId;

#[derive(Debug, Clone)]
pub struct RuntimeAccount {
    pub org_id: i64,
    pub id: ActorId,
    pub management: Option<ResolvedOrg>,
    pub channel_id: Option<String>,
    pub application_id: Option<everruns_contracts::typed_id::ApplicationId>,
}
impl RuntimeAccount {
    pub async fn from_token(auth: &AuthState, token: &str) -> Result<Self, AuthError> {
        let claims = super::jwt::JwtService::new(auth.config.jwt.clone())
            .validate_runtime_token(token)
            .map_err(|_| AuthError::unauthorized("Invalid runtime credential"))?;
        let db = auth
            .db
            .as_ref()
            .ok_or_else(|| AuthError::internal("Runtime identity unavailable"))?;
        let id = claims
            .sub
            .parse()
            .map_err(|_| AuthError::unauthorized("Invalid runtime credential"))?;
        let user = db
            .get_actor(claims.org_id, id)
            .await
            .log_fault("get actor")
            .map_err(|_| AuthError::internal("Runtime identity unavailable"))?
            .ok_or_else(|| AuthError::unauthorized("Runtime account unavailable"))?;
        if user.status != "active" || user.usage != "end_user" {
            return Err(AuthError::unauthorized("Runtime account unavailable"));
        }
        // THREAT[TM-AUTHZ-029]: Publication/version/audience revocation applies on every call.
        if let Some(application) = &claims.application {
            if db
                .application_participant_for_user(application.id, id)
                .await
                .log_fault("application participant for user")
                .map_err(|_| AuthError::internal("Participant unavailable"))?
                .is_some_and(|p| !p.active)
            {
                return Err(AuthError::unauthorized("Application participation revoked"));
            }
            let row = db
                .application(claims.org_id, application.id)
                .await
                .log_fault("get application")
                .map_err(|_| AuthError::internal("Application unavailable"))?
                .ok_or_else(|| AuthError::unauthorized("Application unavailable"))?;
            let config: crate::domains::applications::ApplicationConfig =
                serde_json::from_value(row.config)
                    .map_err(|_| AuthError::unauthorized("Application unavailable"))?;
            if row.status != "published"
                || row.version != application.version
                || !crate::domains::agent_channels::work_chat::identity_admitted(
                    db,
                    claims.org_id,
                    &config.audience(),
                    &application.subject,
                    application.email.as_deref(),
                )
                .await
                .log_fault("check application audience")
                .map_err(|_| AuthError::internal("Application audience unavailable"))?
            {
                return Err(AuthError::unauthorized("Application access revoked"));
            }
            if !db
                .list_actor_bindings(claims.org_id, id)
                .await
                .log_fault("list actor bindings")
                .map_err(|_| AuthError::internal("Runtime identity unavailable"))?
                .iter()
                .any(|b| b.id == claims.binding_id)
            {
                return Err(AuthError::unauthorized("Runtime identity binding revoked"));
            }
            return Ok(Self {
                org_id: claims.org_id,
                id,
                management: None,
                channel_id: None,
                application_id: Some(application.id),
            });
        }
        let channel = db
            .get_ingress_channel_by_public_id(&claims.channel_id)
            .await
            .log_fault("get ingress channel by public id")
            .map_err(|_| AuthError::internal("Channel unavailable"))?
            .ok_or_else(|| AuthError::unauthorized("Runtime channel unavailable"))?;
        if channel.org_id != claims.org_id
            || !channel.enabled
            || channel.channel_status != "live"
            || channel.agent_status != "active"
            || channel.exposures_suspended
        {
            return Err(AuthError::unauthorized("Runtime channel unavailable"));
        }
        // Once attached, a Work Chat is governed only by its Application.
        if db
            .application_for_channel(channel.channel_id)
            .await
            .log_fault("application for channel")
            .map_err(|_| AuthError::internal("Application unavailable"))?
            .is_some()
        {
            return Err(AuthError::unauthorized("Application credential required"));
        }
        if !db
            .list_actor_bindings(claims.org_id, id)
            .await
            .log_fault("list actor bindings")
            .map_err(|_| AuthError::internal("Runtime identity unavailable"))?
            .iter()
            .any(|b| b.id == claims.binding_id)
        {
            return Err(AuthError::unauthorized("Runtime identity binding revoked"));
        }
        Ok(Self {
            org_id: claims.org_id,
            id,
            management: None,
            channel_id: Some(claims.channel_id),
            application_id: None,
        })
    }
    pub async fn connection_target(
        &self,
        db: &crate::storage::StorageBackend,
        resolver: &dyn everruns_core::PermissionResolver,
        raw: &str,
    ) -> Result<ActorId, crate::domains::common::CommandError> {
        if let Some(org) = &self.management {
            return crate::domains::actors::connection_target(
                db,
                resolver,
                &everruns_core::Caller::from(org),
                raw,
            )
            .await;
        }
        if !self.permits_self(raw) {
            return Err(crate::domains::common::CommandError::forbidden(
                "Runtime credentials permit self-service only",
            ));
        }
        Ok(self.id)
    }
    /// Consumer setup is bounded by the channel's effective user MCP attachments.
    pub async fn allowed_mcp_providers(
        &self,
        db: &crate::storage::StorageBackend,
    ) -> anyhow::Result<Option<std::collections::HashSet<String>>> {
        if let Some(application) = self.application_id {
            let mut allowed = std::collections::HashSet::new();
            for resource in db.application_resources(application.uuid()).await? {
                if resource.kind == crate::domains::applications::ApplicationResourceKind::Chat {
                    allowed.extend(
                        self.channel_mcp_providers(db, &resource.resource_id)
                            .await?,
                    );
                }
            }
            return Ok(Some(allowed));
        }
        match &self.channel_id {
            Some(channel) => Ok(Some(self.channel_mcp_providers(db, channel).await?)),
            None if self.management.is_some() => Ok(None),
            None => Ok(Some(std::collections::HashSet::new())),
        }
    }
    async fn channel_mcp_providers(
        &self,
        db: &crate::storage::StorageBackend,
        channel_id: &str,
    ) -> anyhow::Result<std::collections::HashSet<String>> {
        let channel = db
            .get_ingress_channel_by_public_id(channel_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Channel unavailable"))?;
        let agent =
            crate::domains::agents::queries::resolve(db, self.org_id, &channel.agent_public_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Agent unavailable"))?;
        let harness = crate::domains::harnesses::queries::resolve_effective(
            db,
            self.org_id,
            channel.harness_id.into(),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Harness unavailable"))?;
        let registry = crate::platform::oss_capability_registry();
        let mut capabilities = harness.capabilities.clone();
        capabilities.extend(agent.capabilities.clone());
        let expanded =
            everruns_core::capabilities::resolve_capability_configs(&capabilities, &registry)?;
        let contributed =
            everruns_core::capabilities::collect_capability_mcp_servers(&expanded, &registry);
        let merged = everruns_core::merge_scoped_mcp_servers(
            &contributed,
            &everruns_core::merge_scoped_mcp_servers(&harness.mcp_servers, &agent.mcp_servers),
        );
        let mut providers = std::collections::HashSet::new();
        for server in merged.values().filter(|s| s.acts_as.uses_user_grant()) {
            if let Some(preset) = &server.preset {
                if let Some(row) = db
                    .get_mcp_server_by_name(self.org_id, preset.catalog_name())
                    .await?
                    && row.status == "active"
                {
                    providers.insert(everruns_core::mcp_oauth_provider_id_for_uuid(row.id.uuid()));
                }
            } else if let Some(provider) = &server.oauth_provider_id {
                providers.insert(provider.clone());
            }
        }
        // An agent that uses the person's own MCP servers lets them sign in to
        // those servers: a custom server signs in under its own id, a
        // catalog-sourced one under its preset's.
        let uses_user_servers = expanded.iter().any(|config| {
            config.capability_id() == everruns_capabilities::capabilities::USER_MCP_CAPABILITY_ID
                && everruns_capabilities::capabilities::user_mcp_use_enabled(config.config_value())
        });
        if uses_user_servers {
            for server in db
                .list_user_mcp_servers(self.org_id, self.id.uuid())
                .await?
            {
                let id = server.catalog_mcp_server_id.unwrap_or(server.row.id.uuid());
                providers.insert(everruns_core::mcp_oauth_provider_id_for_uuid(id));
            }
        }
        Ok(providers)
    }
    pub async fn permits_provider(
        &self,
        db: &crate::storage::StorageBackend,
        provider: &str,
    ) -> anyhow::Result<bool> {
        if !provider.starts_with("mcp_oauth_") {
            return Ok(true);
        }
        Ok(self
            .allowed_mcp_providers(db)
            .await?
            .is_none_or(|allowed| allowed.contains(provider)))
    }
    pub fn permits_self(&self, raw: &str) -> bool {
        raw == "me" || raw.parse::<ActorId>().ok() == Some(self.id)
    }
}
impl<S> FromRequestParts<S> for RuntimeAccount
where
    S: Send + Sync,
    AuthState: FromRef<S>,
{
    type Rejection = AuthError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AuthError> {
        let auth = AuthState::from_ref(state);
        if !parts.uri.path().contains("/v1/platform/")
            && let Some(token) = parts
                .headers
                .get(header::AUTHORIZATION)
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.split_once(' '))
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
                .map(|(_, t)| t)
            && (super::jwt::JwtService::new(auth.config.jwt.clone())
                .validate_runtime_token(token)
                .is_ok()
                || token
                    .split('.')
                    .nth(1)
                    .and_then(|p| {
                        base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(p)
                            .ok()
                    })
                    .and_then(|p| serde_json::from_slice::<serde_json::Value>(&p).ok())
                    .is_some_and(|p| {
                        p["token_type"] == "runtime_access"
                            || p["token_type"] == "application_access"
                    }))
        {
            return Self::from_token(&auth, token).await;
        }
        let management = AuthUser::from_request_parts(parts, state).await?;
        let org = ResolvedOrg::from_request_parts(parts, state).await?;
        let db = auth
            .db
            .as_ref()
            .ok_or_else(|| AuthError::internal("Runtime identity unavailable"))?;
        let user = db
            .default_actor(org.org_id, management.id)
            .await
            .log_fault("default actor")
            .map_err(|_| AuthError::internal("Runtime identity unavailable"))?;
        Ok(Self {
            org_id: org.org_id,
            id: user.id,
            management: Some(org),
            channel_id: None,
            application_id: None,
        })
    }
}
