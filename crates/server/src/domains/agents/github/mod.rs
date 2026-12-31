// An agent's own GitHub App, as commands: status, connect, disconnect.
//
// Decision: one implementation for every surface. The agent page's REST routes
// (`/v1/platform/agents/{agent_id}/github`, `.../github/connect`) are these commands
// served by the generic HTTP adapter, the `everruns agents github` CLI and MCP
// `execute` run the same commands, and the identity-scoped routes in
// `api::github_apps` (`/v1/platform/actors/{id}/connections/github/app`) call the
// functions below. Only the GitHub redirects (manifest and setup callbacks)
// stay hand-written: they are browser redirects that carry none of our auth.
//
// Decision: `connect` cannot create an App outside a browser. GitHub creates it
// from a manifest the browser form-posts and shows a confirmation page, so the
// `create_app` answer carries `next_step` pointing at the web UI for a CLI or
// MCP caller. An App that already exists answers `install`, a URL any browser
// can open.
//
// See `crate::github_apps` for the flow and THREAT[TM-GHAPP-*].

use everruns_contracts::error_causes::WithCauses as _;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::AGENT_VIEW;
use crate::domains::actors::ACTOR_MANAGE;
use crate::domains::actors::lifecycle::ensure_identity_for_agent;
use crate::domains::common::*;
use crate::github_apps::{
    AppNeeds, EVERRUNS_APP_CONNECTION_TYPE, GITHUB_APP_CONNECTION_TYPE, GITHUB_PROVIDER,
    GitHubAppApi, GitHubAppContext, ManifestInput, SetupState, app_credentials, app_settings_url,
    build_manifest, default_app_name, install_url, manifest_form_action, missing_permissions,
};
use crate::kernel_imports::contracts::typed_id::ActorId;
use crate::storage::connection_resolver::{AsHelper, GitHubIdentityKind};
use crate::storage::{AgentRow, EncryptionService, StorageBackend};

// ============================================================================
// Types
// ============================================================================

/// GitHub as seen from an agent's page.
#[derive(Debug, Default, Serialize, PartialEq, ToSchema)]
pub struct AgentGitHubStatus {
    /// The agent's GitHub page in the console, so a caller can link to it.
    /// Absolute in responses; built as a relative path here because the
    /// console's address is known only where links are decorated.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "https://app.everruns.com/agents/agent_01933b5a000070008000000000000001/github"
    )]
    pub view_url: Option<String>,
    /// The agent's identity, once it has one; disconnect goes through it.
    pub identity_id: Option<String>,
    /// An installation is bound, so tools and triggers work: the agent's own
    /// App's, or a shared Everruns App installation the agent chose.
    pub connected: bool,
    /// The App exists. Without `connected` it was never installed, or its
    /// installation was removed.
    pub app_created: bool,
    pub app_slug: Option<String>,
    pub app_url: Option<String>,
    /// Which GitHub identity the agent acts as: `agent_app` (its own App) or
    /// `everruns_app` (the shared Everruns App). `None` before either exists.
    #[schema(example = "agent_app")]
    pub kind: Option<String>,
    /// The login GitHub shows for the agent, e.g. `pr-summarizer[bot]`, or the
    /// shared App's (`everruns[bot]`) when the agent chose it and the
    /// deployment names its slug; `None` otherwise.
    #[schema(example = "pr-summarizer[bot]")]
    pub bot_login: Option<String>,
    /// The App's settings page on GitHub, where its logo is uploaded
    /// (GitHub has no API for that). `None` when the owner's account kind is
    /// not known, since user and organization Apps live at different paths.
    pub app_settings_url: Option<String>,
    /// GitHub account the App is installed on.
    pub account: Option<String>,
    /// `all` or `selected`.
    #[schema(example = "selected")]
    pub repository_selection: Option<String>,
    /// Permissions new Apps request that this installation lacks (`name:level`),
    /// e.g. `actions:read` for CI triggers on an App created before them.
    /// Empty when not connected.
    pub missing_permissions: Vec<String>,
    /// GitHub accounts this organization already reached, as candidates for
    /// `owner_org` when creating the App: installation accounts of its GitHub
    /// connections and owners of its other agents' Apps. Organizations first,
    /// then users, then accounts of unknown kind; by login within each.
    pub suggested_owners: Vec<GitHubOwnerSuggestion>,
    /// Shared Everruns App installations an org admin linked, which this agent
    /// can choose instead of an App of its own (D3). Empty when none is linked
    /// or the deployment has no shared App.
    pub everruns_app_installations: Vec<EverrunsAppInstallation>,
    /// How the agent acts on GitHub when another agent starts it as a helper
    /// (a subagent or thread): `inherit` (the default) acts through the
    /// starting agent's own GitHub App, `own` through this agent's own
    /// connection.
    #[schema(example = "inherit")]
    pub as_helper: String,
}

/// A GitHub account a new App could be created in.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, ToSchema)]
pub struct GitHubOwnerSuggestion {
    pub login: String,
    pub kind: GitHubAccountKind,
}

/// What kind of GitHub account a login is.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitHubAccountKind {
    Organization,
    User,
    /// Not recorded: connections made before the account type was stored,
    /// and App owners.
    Unknown,
}

impl GitHubAccountKind {
    fn from_github(account_type: Option<&str>) -> Self {
        match account_type {
            Some(t) if t.eq_ignore_ascii_case("organization") => Self::Organization,
            Some(t) if t.eq_ignore_ascii_case("user") => Self::User,
            _ => Self::Unknown,
        }
    }
}

/// Where a new App is created and where the browser lands afterwards.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
pub struct BeginConnectRequest {
    /// GitHub organization that should own a new App. Omit for the personal
    /// account of whoever confirms it on GitHub. A private App can only be
    /// installed on the account that owns it.
    #[serde(default)]
    pub owner_org: Option<String>,
    /// UI path to return to when the flow ends.
    #[serde(default)]
    pub return_to: Option<String>,
}

/// What happens next.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BeginConnectResponse {
    /// GitHub must create the App first. A browser posts `manifest` as the
    /// `manifest` form field to `action` (a top-level navigation, so GitHub's
    /// confirmation page is shown). Outside a browser, follow `next_step`.
    CreateApp {
        action: String,
        manifest: String,
        next_step: String,
    },
    /// The App exists; open `url` in a browser to install it or change which
    /// repositories it can reach.
    Install { url: String, app_slug: String },
}

/// What a disconnect did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitHubDisconnectOutcome {
    /// The installation was removed (and uninstalled on GitHub, best effort).
    /// The App stays, so connecting again reuses it.
    Disconnected,
    /// The App was never installed, so it was forgotten: the next connect
    /// creates a new one, for example in a GitHub organization.
    StartedOver,
}

/// Result of disconnecting an agent from GitHub.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentGitHubDisconnect {
    pub outcome: GitHubDisconnectOutcome,
}

/// `kind` of an agent acting as its own App.
pub const AGENT_APP_KIND: &str = "agent_app";
/// `kind` of an agent acting as the shared Everruns App.
pub const EVERRUNS_APP_KIND: &str = "everruns_app";

const CREATE_APP_NEXT_STEP: &str = "Creating the GitHub App needs a browser: open the agent in the web UI, \
     select Integrations, and choose Connect GitHub on the GitHub card. Run this command again \
     afterwards to get an install link.";

// ============================================================================
// Shared with the identity-scoped routes
// ============================================================================

/// What agents acting as this identity do on GitHub, which decides the write
/// permissions their GitHub App asks for (`github_apps::agent_permissions`):
/// - pushes code when a `repositories` capability, set on the agent or
///   inherited from its harness, has a writable repository or lets the agent
///   add one;
/// - re-runs CI when its `github` capability lets it merge pull requests.
pub(crate) async fn identity_app_needs(
    db: &StorageBackend,
    org_id: i64,
    identity_id: ActorId,
) -> Result<AppNeeds, CommandError> {
    let mut needs = AppNeeds::default();
    for agent in db.list_agents_with_identity(org_id, identity_id).await? {
        needs.merge(agent_app_needs(db, org_id, &agent).await?);
    }
    Ok(needs)
}

/// What one agent does on GitHub (see [`identity_app_needs`]). Also the
/// ceiling of every token its sessions get: agents that share an identity
/// share an App, but each session's token is cut down to its own agent's
/// needs, so a prompt-injected session cannot use a sibling agent's rights.
pub(crate) async fn agent_app_needs(
    db: &StorageBackend,
    org_id: i64,
    agent: &crate::storage::AgentRow,
) -> Result<AppNeeds, CommandError> {
    use everruns_integrations::github::{
        GITHUB_CAPABILITY_ID, GitHubConfig, REPOSITORIES_CAPABILITY_ID, RepositoriesConfig,
    };

    let mut needs = AppNeeds::default();
    let own =
        crate::domains::agents::queries::get_capabilities(db, org_id, agent.id.uuid()).await?;
    let harness =
        crate::domains::harnesses::queries::resolve_effective(db, org_id, agent.harness_id).await?;
    let (inherited, harness_servers) = harness
        .map(|harness| (harness.capabilities, harness.mcp_servers))
        .unwrap_or_default();
    let own_servers: everruns_contracts::runtime::mcp_server::ScopedMcpServers =
        serde_json::from_value(agent.mcp_servers.clone()).unwrap_or_default();
    github_mcp_needs(db, org_id, &harness_servers, &own_servers, &mut needs).await?;
    // The agent's own config replaces the harness's, as at session start.
    let config_of = |id: &str| {
        own.iter()
            .chain(inherited.iter())
            .find(|capability| capability.capability_id() == id)
            .map(|capability| capability.config_value())
    };
    needs.pushes_code |=
        config_of(REPOSITORIES_CAPABILITY_ID).is_some_and(RepositoriesConfig::config_can_push);
    needs.reruns_ci |=
        config_of(GITHUB_CAPABILITY_ID).is_some_and(GitHubConfig::config_allows_merge);
    Ok(needs)
}

/// Whether the agent's own permission settings allow `permission` without a person:
/// `allow`, or a reviewer that decides.
pub(crate) async fn allowed_by_setting(
    db: &StorageBackend,
    org_id: i64,
    agent: &crate::storage::AgentRow,
    permission: &str,
) -> Result<bool, CommandError> {
    // The agent's own config replaces the harness's, as at session start.
    let mut configs =
        crate::domains::agents::queries::get_capabilities(db, org_id, agent.id.uuid()).await?;
    configs.extend(
        crate::domains::harnesses::queries::resolve_effective(db, org_id, agent.harness_id)
            .await?
            .map(|harness| harness.capabilities)
            .unwrap_or_default(),
    );
    Ok(crate::domains::permissions::rules::allowed_by_setting(
        &configs,
        permission,
        &[],
    ))
}

/// Fold the tools of GitHub MCP servers that act as the agent into `needs`.
///
/// Decisions:
/// - Only a catalog preset backed by the agent's GitHub connection
///   (`service_connection_provider = "github"`) and acting as the agent
///   counts: its calls run with the App's token, so a tool the App has no
///   permission for fails with 403 at run time. A person's own grant is
///   theirs, not the App's.
/// - The agent layer replaces the harness layer by name, as at session start.
///   Capability-contributed servers are left out: no capability brings the
///   GitHub MCP server today.
/// - Tools come from the preset's cached tool list. Before it is cached, the
///   `X-MCP-Toolsets` header names the toolsets that will be exposed.
async fn github_mcp_needs(
    db: &StorageBackend,
    org_id: i64,
    harness_servers: &everruns_contracts::runtime::mcp_server::ScopedMcpServers,
    own_servers: &everruns_contracts::runtime::mcp_server::ScopedMcpServers,
    needs: &mut AppNeeds,
) -> Result<(), CommandError> {
    let mut servers = harness_servers.clone();
    servers.extend(own_servers.clone());
    for server in servers.values() {
        let Some(preset) = server.preset.as_ref() else {
            continue;
        };
        if !server.acts_as.uses_service_grant() {
            continue;
        }
        let Some(row) = db
            .get_mcp_server_by_name(org_id, preset.catalog_name())
            .await?
            .filter(|row| row.status == "active")
        else {
            continue;
        };
        let settings = crate::domains::mcp_servers::McpServerService::settings_from_row(&row);
        if settings.service_connection_provider.as_deref() != Some(GITHUB_PROVIDER) {
            continue;
        }
        needs.add_mcp_tools(
            row.cached_tools
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| tool.get("name").and_then(|name| name.as_str())),
        );
        let toolsets = row
            .headers
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, _)| name.eq_ignore_ascii_case("x-mcp-toolsets"))
            .filter_map(|(_, value)| value.as_str())
            .flat_map(|value| value.split(','))
            .map(|toolset| match toolset.trim() {
                // Toolset names of the official server.
                "code_security" => "code_scanning",
                "secret_protection" => "secret_scanning",
                other => other,
            })
            .collect::<Vec<_>>();
        needs.add_mcp_tools(toolsets);
    }
    Ok(())
}

/// The status the agent page shows.
pub(crate) async fn status_for_agent(
    db: &StorageBackend,
    org_id: i64,
    agent: &AgentRow,
    github: &GitHubAppContext,
) -> Result<AgentGitHubStatus, CommandError> {
    let web_url = &github.api.endpoints().web_url;
    let suggested_owners = suggested_owners(db, org_id).await?;
    let everruns_app_installations = choosable_installations(db, github, org_id).await?;
    let view_url = Some(format!("agents/{}/github", agent.public_id));
    let as_helper = db.agent_github_as_helper(org_id, agent.id.uuid()).await?;
    let Some(identity_id) = agent.actor_id else {
        return Ok(AgentGitHubStatus {
            view_url,
            suggested_owners,
            everruns_app_installations,
            as_helper,
            ..AgentGitHubStatus::default()
        });
    };
    let app = db.get_github_app_for_identity(org_id, identity_id).await?;
    let needs = identity_app_needs(db, org_id, identity_id).await?;
    let any_connection = db
        .get_actor_connection(identity_id, GITHUB_PROVIDER)
        .await?;
    // The resolver's identity kind. An App created but not yet installed is
    // still the agent's own identity; a person's token is not an agent kind.
    let kind = match any_connection.as_ref().map(GitHubIdentityKind::of) {
        Some(GitHubIdentityKind::AgentApp) => Some(AGENT_APP_KIND),
        Some(GitHubIdentityKind::EverrunsApp) => Some(EVERRUNS_APP_KIND),
        Some(GitHubIdentityKind::Person) | None => app.as_ref().map(|_| AGENT_APP_KIND),
    };
    // Connected means an installation the agent acts through: its own App's,
    // or a shared App link it chose.
    let connection = any_connection.filter(|c| {
        c.connection_type == GITHUB_APP_CONNECTION_TYPE
            || c.connection_type == EVERRUNS_APP_CONNECTION_TYPE
    });
    let chose_everruns_app = connection
        .as_ref()
        .is_some_and(|c| c.connection_type == EVERRUNS_APP_CONNECTION_TYPE);
    let own_app = app.as_ref().filter(|_| kind == Some(AGENT_APP_KIND));
    let bot_login = match own_app {
        Some(app) => Some(format!("{}[bot]", app.slug)),
        None if chose_everruns_app => github
            .shared_app_slug
            .as_ref()
            .map(|slug| format!("{slug}[bot]")),
        None => None,
    };
    let app_settings_url = own_app.and_then(|app| {
        let owner = app.owner_login.as_deref()?;
        let owner_kind = suggested_owners
            .iter()
            .find(|known| known.login.eq_ignore_ascii_case(owner))
            .map_or(GitHubAccountKind::Unknown, |known| known.kind);
        match owner_kind {
            GitHubAccountKind::Organization => {
                Some(app_settings_url(web_url, &app.slug, Some(owner)))
            }
            GitHubAccountKind::User => Some(app_settings_url(web_url, &app.slug, None)),
            GitHubAccountKind::Unknown => None,
        }
    });
    let repository_selection = connection
        .as_ref()
        .and_then(|c| c.provider_metadata.as_ref())
        .and_then(|m| m.get("repository_selection"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Ok(AgentGitHubStatus {
        view_url,
        identity_id: Some(identity_id.to_string()),
        connected: connection.is_some(),
        app_created: app.is_some(),
        app_slug: app.as_ref().map(|app| app.slug.clone()),
        app_url: app.as_ref().map(|app| app.html_url.clone()),
        kind: kind.map(str::to_string),
        bot_login,
        app_settings_url,
        // Compared with what new agent Apps request; the shared App's
        // permissions are the deployment's, not the agent's to change.
        missing_permissions: connection
            .as_ref()
            .filter(|_| !chose_everruns_app)
            .map(|c| missing_permissions(c.scopes.as_deref(), needs))
            .unwrap_or_default(),
        account: connection.and_then(|c| c.provider_username),
        repository_selection,
        suggested_owners,
        everruns_app_installations,
        as_helper,
    })
}

/// GitHub accounts the org already knows, deduplicated case-insensitively.
///
/// Decision: suggestions come from stored data only, never a GitHub call, so
/// the status stays cheap and offline, and only from this org's rows: a login
/// another org connected must not leak here. A known kind wins over `unknown`
/// when the same login appears twice (an App owner is stored without a type).
async fn suggested_owners(
    db: &StorageBackend,
    org_id: i64,
) -> Result<Vec<GitHubOwnerSuggestion>, CommandError> {
    let mut by_login: std::collections::BTreeMap<String, GitHubOwnerSuggestion> =
        std::collections::BTreeMap::new();
    for row in db.list_known_github_accounts(org_id).await? {
        let login = row.login.trim();
        if login.is_empty() {
            continue;
        }
        let kind = GitHubAccountKind::from_github(row.account_type.as_deref());
        by_login
            .entry(login.to_ascii_lowercase())
            .and_modify(|known| {
                if known.kind == GitHubAccountKind::Unknown && kind != GitHubAccountKind::Unknown {
                    // The typed row came from GitHub's installation answer, so
                    // its spelling is the account's own too.
                    *known = GitHubOwnerSuggestion {
                        login: login.to_string(),
                        kind,
                    };
                }
            })
            .or_insert_with(|| GitHubOwnerSuggestion {
                login: login.to_string(),
                kind,
            });
    }
    let mut owners: Vec<_> = by_login.into_values().collect();
    // Stable within a kind: the map already ordered logins case-insensitively.
    owners.sort_by_key(|owner| owner.kind);
    Ok(owners)
}

/// Start connecting an identity: a manifest to create its App, or the
/// existing App's install URL.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn begin_connect(
    db: &StorageBackend,
    github: &GitHubAppContext,
    encryption: Option<&EncryptionService>,
    org_id: i64,
    user_id: Option<Uuid>,
    identity_id: ActorId,
    identity_name: &str,
    request: BeginConnectRequest,
) -> Result<BeginConnectResponse, CommandError> {
    let encryption =
        encryption.ok_or_else(|| CommandError::unavailable("Encryption not configured"))?;
    let user_id = user_id.ok_or_else(|| CommandError::forbidden("A signed-in user is required"))?;

    let existing = db.get_github_app_for_identity(org_id, identity_id).await?;
    let app_row_id = existing.as_ref().map_or_else(Uuid::new_v4, |app| app.id);
    let setup_state = SetupState::new(
        org_id,
        identity_id.uuid(),
        user_id,
        app_row_id,
        request.return_to,
    )
    .seal(encryption)
    .map_err(CommandError::internal)?;

    let web_url = &github.api.endpoints().web_url;
    if let Some(app) = existing {
        return Ok(BeginConnectResponse::Install {
            url: install_url(web_url, &app.slug, &setup_state),
            app_slug: app.slug,
        });
    }

    let name = default_app_name(&github.api, identity_name).await;
    let manifest = build_manifest(&ManifestInput {
        name: &name,
        api_base_url: &github.api_base_url,
        frontend_url: &github.frontend_url,
        app_row_id,
        needs: identity_app_needs(db, org_id, identity_id).await?,
    });
    Ok(BeginConnectResponse::CreateApp {
        action: manifest_form_action(web_url, request.owner_org.as_deref(), &setup_state),
        manifest: manifest.to_string(),
        next_step: CREATE_APP_NEXT_STEP.to_string(),
    })
}

/// Disconnect an identity from GitHub.
///
/// Uninstalls the App (best effort) and removes the identity's `github`
/// connection. The App itself stays so a reconnect reuses it; GitHub offers no
/// API to delete an App. With no installation, forgets the App instead so the
/// next connect creates a fresh one.
pub(crate) async fn disconnect_identity(
    db: &StorageBackend,
    github: &GitHubAppApi,
    encryption: Option<&EncryptionService>,
    org_id: i64,
    identity_id: ActorId,
) -> Result<GitHubDisconnectOutcome, CommandError> {
    let connection = db
        .get_actor_connection(identity_id, GITHUB_PROVIDER)
        .await?;
    let app = db.get_github_app_for_identity(org_id, identity_id).await?;

    // Only the agent's own App's installation is uninstalled. A shared App
    // installation belongs to the org link and stays installed on GitHub.
    let own_installation = connection
        .as_ref()
        .filter(|c| GitHubIdentityKind::of(c) == GitHubIdentityKind::AgentApp)
        .and_then(|c| c.installation_id);
    if let (Some(app), Some(installation_id)) = (app.as_ref(), own_installation) {
        match app_credentials(encryption, app) {
            Ok(credentials) => {
                if let Err(err) = github
                    .delete_installation(&credentials, installation_id)
                    .await
                {
                    tracing::warn!(error = %err.with_causes(), app_id = app.app_id, "GitHub uninstall failed");
                }
            }
            Err(err) => {
                tracing::warn!(error = %err.with_causes(), "GitHub App key unavailable for uninstall")
            }
        }
    }

    // An App that was created but never installed has no connection. Removing
    // it lets the user start over, for example to create the App in an
    // organization instead of their personal account: a private App can only
    // be installed on the account that owns it. The App itself stays on GitHub
    // for the user to delete there; nothing here can reach it any more.
    if connection.is_none() {
        let app = app.ok_or_else(|| CommandError::not_found("Connection"))?;
        db.delete_github_app(app.id).await?;
        return Ok(GitHubDisconnectOutcome::StartedOver);
    }
    db.delete_actor_connection(identity_id, GITHUB_PROVIDER)
        .await?;
    Ok(GitHubDisconnectOutcome::Disconnected)
}

async fn load_agent(ctx: &Ctx, agent_id: &str) -> Result<AgentRow, CommandError> {
    ctx.db
        .get_agent_by_public_id(ctx.org_id(), agent_id)
        .await?
        .filter(|agent| agent.status == "active")
        .ok_or_else(|| CommandError::not_found("Agent"))
}

// ============================================================================
// GetAgentGitHub
// ============================================================================

/// Show an agent's GitHub connection.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetAgentGitHub {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
}

#[command(
    name = "get_agent_github",
    category = "agents",
    description = "Show an agent's own GitHub App: whether it exists, whether it is installed, on which account, and which permissions it lacks.",
    summary = "Get an agent's GitHub App status",
    method = "GET",
    path = "/v1/platform/agents/{agent_id}/github",
    policy = AGENT_VIEW,
    cli = CliRoute::new(&["agents", "github"], "get").with_examples(&[CliExample::new("Check whether an agent's GitHub App is installed and on which account", "everruns agents github get --agent-id agent_01h9")]),
    http = plain,
    responses((status = 404, description = "Agent not found")),
)]
impl Command for GetAgentGitHub {
    type Output = AgentGitHubStatus;

    async fn execute(self, ctx: &Ctx) -> Result<AgentGitHubStatus, CommandError> {
        let agent = load_agent(ctx, &self.agent_id).await?;
        status_for_agent(&ctx.db, ctx.org_id(), &agent, &ctx.github_apps).await
    }
}

// ============================================================================
// ConnectAgentGitHub
// ============================================================================

/// Start connecting an agent to GitHub.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ConnectAgentGitHub {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
    #[serde(flatten)]
    pub req: BeginConnectRequest,
}

#[command(
    name = "connect_agent_github",
    category = "agents",
    description = "Start connecting an agent to GitHub through its own GitHub App. Returns `install` with a URL to open in a browser when the App exists, or `create_app` when GitHub must first create it, which needs the web UI (Agent > Integrations > Connect GitHub).",
    summary = "Connect an agent to GitHub through its own App",
    method = "POST",
    path = "/v1/platform/agents/{agent_id}/github/connect",
    policy = ACTOR_MANAGE,
    cli = CliRoute::new(&["agents", "github"], "connect").with_examples(&[CliExample::new("Get the link that installs an agent's GitHub App on more repositories", "everruns agents github connect --agent-id agent_01h9 --reason 'Let the reviewer reach the API repo'")]),
    http = plain,
    request_body(BeginConnectRequest),
    responses((status = 404, description = "Agent not found")),
)]
impl Command for ConnectAgentGitHub {
    type Output = BeginConnectResponse;

    async fn execute(self, ctx: &Ctx) -> Result<BeginConnectResponse, CommandError> {
        let agent = load_agent(ctx, &self.agent_id).await?;
        let (identity_id, _) = ensure_identity_for_agent(&ctx.db, ctx.org_id(), &agent).await?;
        let identity = ctx
            .db
            .get_actor(ctx.org_id(), identity_id)
            .await?
            .ok_or_else(|| CommandError::not_found("Actor"))?;
        begin_connect(
            &ctx.db,
            &ctx.github_apps,
            ctx.encryption.as_deref(),
            ctx.org_id(),
            ctx.caller.user_id,
            identity_id,
            &identity.name,
            self.req,
        )
        .await
    }
}

// ============================================================================
// DisconnectAgentGitHub
// ============================================================================

/// Disconnect an agent from GitHub, or start over with a new App.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DisconnectAgentGitHub {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
}

#[command(
    name = "disconnect_agent_github",
    category = "agents",
    description = "Disconnect an agent from GitHub: uninstall its GitHub App and remove the connection, keeping the App for a later reconnect. When the App was never installed, forget it instead, so the next connect creates a new one (for example in a GitHub organization).",
    summary = "Disconnect an agent from GitHub",
    method = "DELETE",
    path = "/v1/platform/agents/{agent_id}/github",
    policy = ACTOR_MANAGE,
    cli = CliRoute::new(&["agents", "github"], "disconnect").with_examples(&[
        CliExample::new("Uninstall an agent's GitHub App and remove its connection", "everruns agents github disconnect --agent-id agent_01h9 --reason 'Reviewer retired'"),
        CliExample::new("Start over after creating the App on the wrong account, before installing it", "everruns agents github disconnect --agent-id agent_01h9 --reason 'Recreate the App in the acme organization'"),
    ]),
    http = plain,
    responses((status = 404, description = "Agent or GitHub connection not found")),
)]
impl Command for DisconnectAgentGitHub {
    type Output = AgentGitHubDisconnect;

    async fn execute(self, ctx: &Ctx) -> Result<AgentGitHubDisconnect, CommandError> {
        let agent = load_agent(ctx, &self.agent_id).await?;
        let identity_id = agent
            .actor_id
            .ok_or_else(|| CommandError::not_found("Connection"))?;
        let outcome = disconnect_identity(
            &ctx.db,
            &ctx.github_apps.api,
            ctx.encryption.as_deref(),
            ctx.org_id(),
            identity_id,
        )
        .await?;
        Ok(AgentGitHubDisconnect { outcome })
    }
}

// ============================================================================
// SetAgentGitHubAsHelper
// ============================================================================

/// How the agent acts on GitHub when another agent starts it.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
pub struct AsHelperRequest {
    /// `inherit`: act through the starting agent's own GitHub App (the
    /// default). `own`: act through this agent's own GitHub connection.
    #[schema(example = "own")]
    pub as_helper: String,
}

/// Choose how an agent acts on GitHub when another agent starts it.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct SetAgentGitHubAsHelper {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
    #[serde(flatten)]
    pub req: AsHelperRequest,
}

#[command(
    name = "set_agent_github_as_helper",
    category = "agents",
    summary = "Choose an agent's GitHub when another agent starts it",
    description = "Choose how an agent acts on GitHub when another agent starts it as a helper (a subagent or thread). `inherit`, the default, acts through the starting agent's own GitHub App, narrowed to what this agent may do; `own` always uses this agent's own GitHub connection.",
    method = "PUT",
    path = "/v1/platform/agents/{agent_id}/github/as-helper",
    policy = AGENT_GITHUB_IDENTITY_MANAGE,
    cli = CliRoute::new(&["agents", "github"], "as-helper").with_examples(&[
        CliExample::new("Keep a reviewer's own GitHub App when another agent starts it", "everruns agents github as-helper --agent-id agent_01h9 --as-helper own --reason 'Reviews should show as the reviewer bot'"),
        CliExample::new("Let a helper act through the GitHub App of the agent that starts it", "everruns agents github as-helper --agent-id agent_01h9 --as-helper inherit --reason 'Developer works for Housekeeping'"),
    ]),
    http = plain,
    request_body(AsHelperRequest),
    responses(
        (status = 400, description = "as_helper is not inherit or own"),
        (status = 404, description = "Agent not found"),
    ),
)]
impl Command for SetAgentGitHubAsHelper {
    type Output = AgentGitHubStatus;

    async fn execute(self, ctx: &Ctx) -> Result<AgentGitHubStatus, CommandError> {
        let mode = match self.req.as_helper.as_str() {
            "inherit" => AsHelper::Inherit,
            "own" => AsHelper::Own,
            _ => {
                return Err(CommandError::bad_request(
                    "as_helper must be inherit or own",
                ));
            }
        };
        let agent = load_agent(ctx, &self.agent_id).await?;
        ctx.db
            .set_agent_github_as_helper(ctx.org_id(), agent.id.uuid(), mode.as_str())
            .await?;
        status_for_agent(&ctx.db, ctx.org_id(), &agent, &ctx.github_apps).await
    }
}

mod everruns_app;
use everruns_app::choosable_installations;
pub use everruns_app::{
    AGENT_GITHUB_IDENTITY_MANAGE, EverrunsAppInstallation, UseAgentEverrunsApp,
    UseEverrunsAppRequest,
};

#[cfg(test)]
mod everruns_app_tests;
#[cfg(test)]
mod tests;
