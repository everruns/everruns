use crate::domains::common::{CliExample, CliRoute, Command, CommandError, Ctx, command};
use crate::kernel_imports::{CapabilityId, contracts::typed_id::AgentId};
use crate::storage::{
    CredentialBindingRow, UpsertAgentHttpCredentialRow, UpsertCredentialBindingRow,
};
use everruns_contracts::runtime::{SecretAuth, SecretBinding};
use everruns_core::mcp::McpCapabilityIdExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use utoipa::ToSchema;
use uuid::Uuid;

use super::AGENT_MANAGE;

/// Revoke every service-owned grant held by an agent's identity.
///
/// Archival and deletion are the same lifecycle transition as far as grants are
/// concerned, and each has its own API route, so both call this rather than
/// repeating the revocation and risking one of them drifting.
pub(crate) async fn revoke_agent_grants(
    ctx: &Ctx,
    row: &crate::storage::AgentRow,
) -> Result<(), CommandError> {
    if let Some(identity_id) = row.virtual_user_id {
        ctx.db
            .delete_all_virtual_user_connections(identity_id)
            .await?;
    }
    Ok(())
}

const MAX_NAME_LEN: usize = 255;

/// How a write-only agent credential reaches the outside world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentCredentialKind {
    /// Injected into one top-level argument of an attached MCP tool.
    McpParameter,
    /// Injected by the shell's HTTP layer into requests to one URL; the shell
    /// sees `$ENV_NAME` as a placeholder (a bound secret).
    Http,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
/// Metadata for a write-only credential bound to one agent: either an MCP
/// tool parameter or an HTTP API the agent's shell calls.
pub struct AgentCredentialBinding {
    /// Stable credential binding identifier.
    #[schema(example = "01933b5a-0000-7000-8000-000000000001")]
    pub id: Uuid,
    /// Agent that exclusively owns and may use this credential.
    #[schema(example = "agent_01933b5a000070008000000000000001")]
    pub agent_id: String,
    /// How the credential is injected.
    pub kind: AgentCredentialKind,
    /// Name of the attached MCP server (`mcp_parameter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "visti")]
    pub mcp_server_name: Option<String>,
    /// Exact MCP endpoint authorized to receive the credential (`mcp_parameter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://visti.sh/mcp")]
    pub mcp_server_url: Option<String>,
    /// MCP tool whose outbound call receives the credential (`mcp_parameter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "visti_send")]
    pub tool_name: Option<String>,
    /// Top-level tool argument injected by the server (`mcp_parameter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "channel_key")]
    pub parameter_name: Option<String>,
    /// Env var the agent's shell uses as a placeholder (`http`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "JEV_API_KEY")]
    pub env_name: Option<String>,
    /// URL prefix and auth form the value may be sent with (`http`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<SecretBinding>,
    /// Human-readable credential label.
    #[schema(example = "Visti channel key")]
    pub label: String,
    /// Optional explanation of why the credential is needed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Delivers scheduled status notifications")]
    pub description: Option<String>,
    /// Whether an encrypted value has been provisioned.
    #[schema(example = true)]
    pub configured: bool,
    /// RFC 3339 creation time.
    #[schema(example = "2026-08-08T16:00:00Z")]
    pub created_at: String,
    /// RFC 3339 last-update time.
    #[schema(example = "2026-08-08T16:05:00Z")]
    pub updated_at: String,
    /// Relative UI route where the user can securely provision the value.
    #[schema(example = "/agents/agent_01933b5a000070008000000000000001?tab=credentials")]
    pub setup_url: String,
}

impl AgentCredentialBinding {
    pub fn from_row(row: CredentialBindingRow, public_agent_id: &str) -> Self {
        Self {
            id: row.id,
            agent_id: public_agent_id.to_string(),
            kind: if row.kind == "http" {
                AgentCredentialKind::Http
            } else {
                AgentCredentialKind::McpParameter
            },
            mcp_server_name: row.mcp_server_name,
            mcp_server_url: row.mcp_server_url,
            tool_name: row.tool_name,
            parameter_name: row.parameter_name,
            env_name: row.env_name,
            binding: row.binding.map(|binding| binding.0),
            label: row.label,
            description: row.description,
            configured: row.value_encrypted.is_some(),
            created_at: row.created_at.to_rfc3339(),
            updated_at: row.updated_at.to_rfc3339(),
            setup_url: format!("/agents/{public_agent_id}?tab=credentials"),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
/// Declare a credential requirement for an agent: an attached MCP tool's
/// parameter (`mcp_server_name`, `tool_name`, `parameter_name`), or an HTTP
/// API the agent's shell calls (`env_name`, `url`, `auth`).
pub struct CreateAgentCredentialBinding {
    /// Agent ID, populated from the request path by the HTTP API.
    #[serde(default)]
    #[schema(example = "agent_01933b5a000070008000000000000001")]
    pub agent_id: String,
    /// Name of an MCP server attached to the agent (MCP tool parameter).
    #[serde(default)]
    #[schema(example = "visti")]
    pub mcp_server_name: Option<String>,
    /// MCP tool whose outbound call requires the credential (MCP tool parameter).
    #[serde(default)]
    #[schema(example = "visti_send")]
    pub tool_name: Option<String>,
    /// Top-level tool argument to inject outside model context (MCP tool parameter).
    #[serde(default)]
    #[schema(example = "channel_key")]
    pub parameter_name: Option<String>,
    /// Env var name the agent's shell uses as a placeholder (HTTP API).
    #[serde(default)]
    #[schema(example = "JEV_API_KEY")]
    pub env_name: Option<String>,
    /// HTTPS URL prefix the value may be sent to (HTTP API).
    #[serde(default)]
    #[schema(example = "https://api.typesafe.ai")]
    pub url: Option<String>,
    /// `bearer` (default) sends `Authorization: Bearer <value>`; `header`
    /// sends the value in `header_name` (HTTP API).
    #[serde(default)]
    #[schema(example = "bearer")]
    pub auth: Option<String>,
    /// Header that carries the value when `auth` is `header` (HTTP API).
    #[serde(default)]
    #[schema(example = "X-Api-Key")]
    pub header_name: Option<String>,
    /// Human-readable label shown in the secure setup UI.
    #[schema(example = "Visti channel key")]
    pub label: String,
    /// Optional explanation of how the credential will be used.
    #[serde(default)]
    #[schema(example = "Delivers scheduled status notifications")]
    pub description: Option<String>,
}

#[command(
    name = "create_agent_credential_binding",
    category = "agents",
    description = "Create a write-only Agent credential setup requirement: one attached MCP tool parameter, or an HTTP API the agent's shell calls with $ENV_NAME (the value is injected only into requests to the bound URL). This command never accepts a secret value; the user completes setup in the Agent Credentials UI.",
    method = "POST",
    path = "/v1/platform/agents/{agent_id}/credentials",
    policy = AGENT_MANAGE,
    cli = CliRoute::new(&["agents", "credentials"], "create").with_examples(&[CliExample::new("Declare that an MCP tool needs a secret the model must never see", "everruns agents credentials create --agent-id agent_01h9 --mcp-server-name visti --tool-name visti_send --parameter-name channel_key --label 'Visti channel key' --reason 'Notify the on-call channel'",), CliExample::new("Declare an API key the agent's shell sends to one host without seeing it", "everruns agents credentials create --agent-id agent_01h9 --env-name JEV_API_KEY --url https://api.typesafe.ai --label 'Jev API key' --reason 'Ask Jev for triage decisions'",)]),
)]
impl Command for CreateAgentCredentialBinding {
    type Output = AgentCredentialBinding;

    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        validate_component("label", &self.label)?;
        if self.description.as_ref().is_some_and(|v| v.len() > 2_000) {
            return Err(CommandError::bad_request(
                "Credential description must be 2000 characters or less",
            ));
        }

        let public_agent_id = self.agent_id.clone();
        let agent_id: AgentId = self
            .agent_id
            .parse()
            .map_err(|_| CommandError::bad_request("Invalid agent ID"))?;
        let agent = ctx
            .db
            .get_agent(ctx.org_id(), agent_id)
            .await?
            .ok_or_else(|| CommandError::not_found("Agent"))?;

        if let Some(env_name) = self.env_name {
            if self.mcp_server_name.is_some()
                || self.tool_name.is_some()
                || self.parameter_name.is_some()
            {
                return Err(CommandError::bad_request(
                    "A credential is either an HTTP API (env_name, url) or an MCP tool parameter, not both",
                ));
            }
            let binding = http_binding(
                &env_name,
                self.url.as_deref(),
                self.auth.as_deref(),
                self.header_name,
            )?;
            let row = ctx
                .db
                .upsert_agent_http_credential(UpsertAgentHttpCredentialRow {
                    org_id: ctx.org_id(),
                    agent_id: agent.id,
                    env_name,
                    binding,
                    label: self.label,
                    description: self.description,
                })
                .await?;
            return Ok(AgentCredentialBinding::from_row(row, &public_agent_id));
        }

        if self.url.is_some() || self.auth.is_some() || self.header_name.is_some() {
            return Err(CommandError::bad_request(
                "url, auth and header_name need env_name (an HTTP API credential)",
            ));
        }
        let (Some(mcp_server_name), Some(tool_name), Some(parameter_name)) =
            (self.mcp_server_name, self.tool_name, self.parameter_name)
        else {
            return Err(CommandError::bad_request(
                "Give env_name and url for an HTTP API credential, or mcp_server_name, tool_name and parameter_name for an MCP tool parameter",
            ));
        };
        validate_component("MCP server name", &mcp_server_name)?;
        validate_component("tool name", &tool_name)?;
        validate_component("parameter name", &parameter_name)?;
        if parameter_name.contains('.') {
            return Err(CommandError::bad_request(
                "Only top-level MCP tool parameters can be bound",
            ));
        }

        let mcp_server_url = resolve_attached_server_url(ctx, &agent, &mcp_server_name).await?;

        let row = ctx
            .db
            .upsert_credential_binding(UpsertCredentialBindingRow {
                org_id: ctx.org_id(),
                agent_id: agent.id,
                mcp_server_name,
                mcp_server_url,
                tool_name,
                parameter_name,
                label: self.label,
                description: self.description,
            })
            .await?;
        Ok(AgentCredentialBinding::from_row(row, &public_agent_id))
    }
}

/// Build and validate an HTTP credential's binding: an env var name, an
/// HTTPS URL prefix without credentials, query or fragment, and a header form.
pub(crate) fn http_binding(
    env_name: &str,
    url: Option<&str>,
    auth: Option<&str>,
    header_name: Option<String>,
) -> Result<SecretBinding, CommandError> {
    let url = url.ok_or_else(|| {
        CommandError::bad_request("An HTTP API credential needs the url it may be sent to")
    })?;
    let auth = match (auth.unwrap_or("bearer"), header_name) {
        ("bearer", None) => SecretAuth::Bearer,
        ("header", Some(name)) => SecretAuth::Header { name },
        ("header", None) => {
            return Err(CommandError::bad_request("auth 'header' needs header_name"));
        }
        ("bearer", Some(_)) => {
            return Err(CommandError::bad_request(
                "header_name only applies to auth 'header'",
            ));
        }
        (other, _) => {
            return Err(CommandError::bad_request(format!(
                "Unknown auth '{other}': use 'bearer' or 'header'"
            )));
        }
    };
    crate::domains::session_storage::validate_binding(
        env_name,
        SecretBinding {
            url: url.to_string(),
            auth,
        },
    )
}

/// The internal id of the agent a session runs, for credentials stored on the
/// agent from inside a session (MCP elicitation).
pub(crate) async fn agent_of_session(ctx: &Ctx, session_id: &str) -> Result<AgentId, CommandError> {
    let session_id = crate::domains::session_storage::queries::parse_owned_session_id(session_id)?;
    let session = ctx
        .db
        .get_session(ctx.org_id(), session_id)
        .await?
        .ok_or_else(|| CommandError::not_found("Session"))?;
    session.agent_id.ok_or_else(|| {
        CommandError::bad_request("This session has no agent to store the credential on")
    })
}

/// Declare an HTTP credential on the agent and store its value in one step.
/// Only for flows where the person typing the value is the one approving the
/// binding (MCP URL elicitation): the binding comes from a signed intent.
pub(crate) async fn store_agent_http_credential(
    ctx: &Ctx,
    agent_id: AgentId,
    env_name: &str,
    binding: SecretBinding,
    value: &str,
) -> Result<(), CommandError> {
    let binding = crate::domains::session_storage::validate_binding(env_name, binding)?;
    if value.is_empty() || value.len() > 64 * 1024 {
        return Err(CommandError::bad_request(
            "Credential value must be between 1 byte and 64 KiB",
        ));
    }
    let row = ctx
        .db
        .upsert_agent_http_credential(UpsertAgentHttpCredentialRow {
            org_id: ctx.org_id(),
            agent_id,
            env_name: env_name.to_string(),
            binding,
            label: env_name.to_string(),
            description: None,
        })
        .await?;
    let revision:Option<i64>=sqlx::query_scalar("SELECT r.revision FROM resource_access r JOIN credential_bindings c ON c.id=r.id WHERE r.org_id=$1 AND r.id=$2 AND r.revoked_at IS NULL AND c.binding=$3").bind(ctx.org_id()).bind(row.id).bind(serde_json::json!(row.binding)).fetch_optional(ctx.db.pool()).await.map_err(|e|CommandError::internal(e.into()))?;
    let revision = revision.ok_or_else(|| {
        CommandError::bad_request("Credential binding changed; retry secure setup")
    })?;
    crate::domains::credentials::management::set_value(
        ctx,
        row.id,
        value.to_string(),
        None,
        revision,
    )
    .await?;
    Ok(())
}

/// Whether the agent holds a configured HTTP credential with this name and
/// exactly this binding.
pub(crate) async fn agent_http_credential_configured(
    ctx: &Ctx,
    agent_id: AgentId,
    env_name: &str,
    binding: &SecretBinding,
) -> Result<bool, CommandError> {
    Ok(ctx
        .db
        .list_credential_bindings(ctx.org_id(), agent_id)
        .await?
        .into_iter()
        .any(|row| {
            row.value_encrypted.is_some()
                && row.env_name.as_deref() == Some(env_name)
                && row.binding.as_ref().map(|b| &b.0) == Some(binding)
        }))
}

fn validate_component(label: &str, value: &str) -> Result<(), CommandError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_NAME_LEN {
        return Err(CommandError::bad_request(format!(
            "{label} must be between 1 and {MAX_NAME_LEN} non-whitespace characters"
        )));
    }
    Ok(())
}

async fn resolve_attached_server_url(
    ctx: &Ctx,
    agent: &crate::storage::AgentRow,
    requested_name: &str,
) -> Result<String, CommandError> {
    let scoped: everruns_core::ScopedMcpServers =
        serde_json::from_value(agent.mcp_servers.clone()).unwrap_or_default();
    if let Some(server) = scoped.get(requested_name) {
        return Ok(server.url.clone());
    }

    let capabilities = ctx.db.get_agent_capabilities(agent.id.uuid()).await?;
    for capability in capabilities {
        let capability_id = CapabilityId::new(capability.capability_id);
        let Some(server_id) = capability_id.mcp_server_id() else {
            continue;
        };
        let Some(server) = ctx.db.get_mcp_server(ctx.org_id(), server_id).await? else {
            continue;
        };
        if server.status == "active" && server.name == requested_name {
            return Ok(server.url);
        }
    }

    Err(CommandError::bad_request(format!(
        "MCP server '{requested_name}' is not attached to this Agent"
    )))
}

/// Preserve the worker's connection-required result for an unattended user OAuth attachment.
///
/// A descriptor is not credential authority. Only a proved invocation with no
/// user may defer to OAuth here; unknown invocations, private-context denials,
/// non-OAuth attachments, and storage failures still use strict resolution.
pub async fn resolve_runtime_server_secret_bindings(
    db: &crate::storage::StorageBackend,
    encryption: Option<&crate::storage::EncryptionService>,
    org_id: i64,
    invocation: Option<everruns_contracts::runtime::credential_services::CredentialInvocation>,
    server: &crate::domains::mcp_servers::McpServerResolved,
) -> anyhow::Result<HashMap<String, Vec<everruns_core::mcp::McpSecretBinding>>> {
    if let Some(invocation) = invocation
        && server.acts_as == everruns_core::McpServerActsAs::User
        && server.auth_mode == everruns_core::McpServerAuthMode::OAuth
        && server.oauth_provider_id.is_some()
        && server.api_key.is_none()
        && !server
            .headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("authorization"))
    {
        let unattended: bool = sqlx::query_scalar(
            r#"SELECT EXISTS (
                SELECT 1 FROM runtime_invocations i
                JOIN sessions s ON s.id=i.session_id AND s.org_id=i.org_id
                LEFT JOIN virtual_users v ON v.id=i.virtual_user_id AND v.org_id=i.org_id
                WHERE i.org_id=$1 AND i.session_id=$2 AND i.input_message_id=$3
                  AND (i.virtual_user_id IS NULL OR v.usage='application')
            )"#,
        )
        .bind(org_id)
        .bind(invocation.session_id.uuid())
        .bind(invocation.input_message_id)
        .fetch_one(db.pool())
        .await?;
        if unattended {
            // The worker must resolve this OAuth grant before sending. With no
            // invoking user it returns connection_required, never an owner's
            // token. Do not fetch or decrypt any parameter bindings first.
            return Ok(HashMap::new());
        }
    }
    resolve_runtime_secret_bindings(
        db,
        encryption,
        org_id,
        invocation,
        server.acts_as,
        &server.name,
        &server.url,
    )
    .await
}

/// Scope and current invocation are checked again immediately before MCP send.
pub async fn resolve_runtime_secret_bindings(
    db: &crate::storage::StorageBackend,
    encryption: Option<&crate::storage::EncryptionService>,
    org_id: i64,
    invocation: Option<everruns_contracts::runtime::credential_services::CredentialInvocation>,
    acts_as: everruns_core::McpServerActsAs,
    server_name: &str,
    server_url: &str,
) -> anyhow::Result<HashMap<String, Vec<everruns_core::mcp::McpSecretBinding>>> {
    let Some(invocation) = invocation else {
        return Ok(HashMap::new());
    };
    let ctx = credential_context(db, encryption, org_id);
    let rows = crate::domains::credentials::service::mcp_rows(&ctx, invocation, acts_as).await?;
    let mut result: HashMap<String, Vec<everruns_core::mcp::McpSecretBinding>> = HashMap::new();
    for row in rows
        .into_iter()
        .filter(|r| r.mcp_server_name == server_name)
    {
        let value = if url::Url::parse(&row.mcp_server_url)
            .is_ok_and(|bound| url::Url::parse(server_url).is_ok_and(|target| bound == target))
            && row.expires_at.is_none_or(|e| e > chrono::Utc::now())
        {
            match (row.value_encrypted.as_deref(), encryption) {
                (Some(v), Some(e)) => Some(e.decrypt_to_string(v)?),
                _ => None,
            }
        } else {
            None
        };
        let bindings = result.entry(row.tool_name).or_default();
        if bindings
            .iter()
            .any(|b| b.parameter_name == row.parameter_name)
        {
            anyhow::bail!("Ambiguous MCP credential; select a unique binding");
        }
        bindings.push(everruns_core::mcp::McpSecretBinding {
            parameter_name: row.parameter_name,
            value,
            setup_url: row.setup_url,
            label: row.label,
        });
    }
    Ok(result)
}
fn credential_context(
    db: &crate::storage::StorageBackend,
    encryption: Option<&crate::storage::EncryptionService>,
    org_id: i64,
) -> Ctx {
    Ctx::minimal(
        everruns_core::Caller::internal(org_id),
        std::sync::Arc::new(db.clone()),
        encryption.cloned().map(std::sync::Arc::new),
        std::sync::Arc::new(everruns_core::DefaultPermissionResolver),
    )
}

pub async fn list_secret_binding_metadata(
    db: &crate::storage::StorageBackend,
    org_id: i64,
    invocation: Option<everruns_contracts::runtime::credential_services::CredentialInvocation>,
) -> anyhow::Result<Vec<everruns_core::McpSecretBindingMetadata>> {
    let Some(invocation) = invocation else {
        return Ok(Vec::new());
    };
    let ctx = credential_context(db, None, org_id);
    let rows = crate::domains::credentials::service::mcp_rows(
        &ctx,
        invocation,
        everruns_core::McpServerActsAs::UserOrService,
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| everruns_core::McpSecretBindingMetadata {
            server_name: r.mcp_server_name,
            tool_name: r.tool_name,
            parameter_name: r.parameter_name,
            configured: r.value_encrypted.is_some()
                && r.expires_at.is_none_or(|e| e > chrono::Utc::now()),
            setup_url: r.setup_url,
        })
        .collect())
}
