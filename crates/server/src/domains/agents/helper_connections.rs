//! How an agent uses each kind of connection when another agent starts it as
//! a helper (a subagent or thread, recorded as `parent_session_id`).
//!
//! Decisions (owner approved 2026-12-17,
//! knowledge/integrations/helper-connections.md):
//! - One setting per agent and kind: `inherit` acts through the starting
//!   agent's connection, `own` through the helper's own. Kinds: `github`
//!   (the agent's GitHub App, D9 of the GitHub model), `slack` (the
//!   starting agent's Slack conversation) and `mcp` (MCP servers the
//!   starting agent signed in to as itself).
//! - Defaults: `inherit` for github and mcp. `slack` defaults to `own`: with
//!   `inherit`, everything a helper sends with `send_message` posts into the
//!   starting agent's Slack thread, which an existing helper never did.
//! - Lending walks up the chain of starters while each one inherits, at most
//!   [`MAX_LENDING_HOPS`], within one org. Only an agent's own connections
//!   are lent, never a person's grant (TM-GITHUB-010 generalised).
//! - A lent connection is authorized as the lender's session and narrowed to
//!   the helper's own configuration by the caller.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{AGENT_MANAGE, AGENT_VIEW};
use crate::domains::common::*;
use crate::kernel_imports::contracts::typed_id::SessionId;
use crate::storage::{AgentRow, SessionRow, StorageBackend};

/// How many starters a helper may borrow through, counting its own parent.
pub const MAX_LENDING_HOPS: usize = 4;

/// A kind of connection a helper may borrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HelperConnectionKind {
    Github,
    Slack,
    Mcp,
}

impl HelperConnectionKind {
    pub const ALL: [Self; 3] = [Self::Github, Self::Slack, Self::Mcp];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Slack => "slack",
            Self::Mcp => "mcp",
        }
    }

    pub fn parse(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == kind)
    }

    /// The mode an agent with no stored setting uses.
    pub fn default_mode(self) -> HelperMode {
        match self {
            Self::Github | Self::Mcp => HelperMode::Inherit,
            Self::Slack => HelperMode::Own,
        }
    }
}

/// Whether a helper borrows the starting agent's connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HelperMode {
    /// Act through the starting agent's connection.
    Inherit,
    /// Act through this agent's own connection.
    Own,
}

impl HelperMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Own => "own",
        }
    }

    pub fn parse(mode: &str) -> Option<Self> {
        match mode {
            "inherit" => Some(Self::Inherit),
            "own" => Some(Self::Own),
            _ => None,
        }
    }
}

/// The agent's mode for `kind`, its stored setting or the kind's default.
pub async fn helper_mode(
    db: &StorageBackend,
    org_id: i64,
    agent_id: uuid::Uuid,
    kind: HelperConnectionKind,
) -> anyhow::Result<HelperMode> {
    Ok(db
        .agent_helper_connection_mode(org_id, agent_id, kind.as_str())
        .await?
        .and_then(|mode| HelperMode::parse(&mode))
        .unwrap_or_else(|| kind.default_mode()))
}

/// The sessions `session` may borrow a `kind` connection from, nearest
/// first: its starter while its own agent inherits, then that starter's
/// starter while the starter's agent inherits too, up to
/// [`MAX_LENDING_HOPS`]. Empty for a root session, an agent set to `own`, or
/// a session with no agent. A starter in another org ends the chain.
pub async fn lenders(
    db: &StorageBackend,
    session: &SessionRow,
    kind: HelperConnectionKind,
) -> anyhow::Result<Vec<SessionRow>> {
    let mut chain = Vec::new();
    let mut current = session.clone();
    while chain.len() < MAX_LENDING_HOPS {
        let (Some(agent), Some(parent)) = (current.agent_id, current.parent_session_id) else {
            break;
        };
        if helper_mode(db, current.org_id, agent.uuid(), kind).await? != HelperMode::Inherit {
            break;
        }
        let Some(starter) = db.get_session_unscoped(parent).await? else {
            break;
        };
        if starter.org_id != session.org_id {
            break;
        }
        chain.push(starter.clone());
        current = starter;
    }
    Ok(chain)
}

/// One kind's setting as the API shows it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, ToSchema)]
pub struct HelperConnectionSetting {
    pub kind: HelperConnectionKind,
    pub mode: HelperMode,
    /// Whether `mode` is the kind's default (no stored setting).
    pub is_default: bool,
}

/// How an agent uses each kind of connection when another agent starts it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, ToSchema)]
pub struct AgentHelperConnections {
    pub agent_id: String,
    pub settings: Vec<HelperConnectionSetting>,
}

async fn load_agent(ctx: &Ctx, agent_id: &str) -> Result<AgentRow, CommandError> {
    ctx.db
        .get_agent_by_public_id(ctx.org_id(), agent_id)
        .await?
        .filter(|agent| agent.status == "active")
        .ok_or_else(|| CommandError::not_found("Agent"))
}

async fn settings_for(
    db: &StorageBackend,
    org_id: i64,
    agent: &AgentRow,
) -> Result<AgentHelperConnections, CommandError> {
    let stored = db
        .agent_helper_connection_modes(org_id, agent.id.uuid())
        .await?;
    let settings = HelperConnectionKind::ALL
        .into_iter()
        .map(|kind| {
            let mode = stored
                .iter()
                .find(|(k, _)| k == kind.as_str())
                .and_then(|(_, mode)| HelperMode::parse(mode));
            HelperConnectionSetting {
                kind,
                mode: mode.unwrap_or_else(|| kind.default_mode()),
                is_default: mode.is_none(),
            }
        })
        .collect();
    Ok(AgentHelperConnections {
        agent_id: agent.id.to_string(),
        settings,
    })
}

// ============================================================================
// GetAgentHelperConnections
// ============================================================================

/// Show how an agent uses each kind of connection when another agent starts it.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetAgentHelperConnections {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
}

#[command(
    name = "get_agent_helper_connections",
    category = "agents",
    summary = "Get an agent's connections when another agent starts it",
    description = "Show, for GitHub, Slack and MCP sign-ins, whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) when another agent starts it as a helper (a subagent or thread). GitHub and MCP default to `inherit`, Slack to `own`.",
    method = "GET",
    path = "/v1/platform/agents/{agent_id}/helper-connections",
    policy = AGENT_VIEW,
    cli = CliRoute::new(&["agents", "helper-connections"], "get").with_examples(&[CliExample::new("See which connections a helper borrows from the agent that starts it", "everruns agents helper-connections get --agent-id agent_01h9")]),
    http = plain,
    responses((status = 404, description = "Agent not found")),
)]
impl Command for GetAgentHelperConnections {
    type Output = AgentHelperConnections;

    async fn execute(self, ctx: &Ctx) -> Result<AgentHelperConnections, CommandError> {
        let agent = load_agent(ctx, &self.agent_id).await?;
        settings_for(&ctx.db, ctx.org_id(), &agent).await
    }
}

// ============================================================================
// SetAgentHelperConnection
// ============================================================================

/// One kind's mode.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
pub struct HelperConnectionRequest {
    /// `github`, `slack` or `mcp`.
    #[schema(example = "slack")]
    pub kind: String,
    /// `inherit`: act through the starting agent's connection. `own`: act
    /// through this agent's own.
    #[schema(example = "inherit")]
    pub mode: String,
}

/// Choose how an agent uses one kind of connection when another agent starts it.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct SetAgentHelperConnection {
    /// Agent's prefixed public identifier.
    pub agent_id: String,
    #[serde(flatten)]
    pub req: HelperConnectionRequest,
}

#[command(
    name = "set_agent_helper_connection",
    category = "agents",
    summary = "Choose an agent's connection when another agent starts it",
    description = "Choose whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) for one kind of connection (`github`, `slack` or `mcp`) when another agent starts it as a helper. A helper that inherits Slack posts its messages into the starting agent's current Slack thread, as that agent's bot; one that inherits MCP uses the MCP servers the starting agent signed in to as itself. Lent connections are narrowed to what this agent may do.",
    method = "PUT",
    path = "/v1/platform/agents/{agent_id}/helper-connections",
    policy = AGENT_MANAGE,
    cli = CliRoute::new(&["agents", "helper-connections"], "set").with_examples(&[
        CliExample::new("Let a helper post in the Slack thread of the agent that starts it", "everruns agents helper-connections set --agent-id agent_01h9 --kind slack --mode inherit --reason 'Developer reports progress in Housekeeping threads'"),
        CliExample::new("Keep a reviewer's own GitHub App when another agent starts it", "everruns agents helper-connections set --agent-id agent_01h9 --kind github --mode own --reason 'Reviews should show as the reviewer bot'"),
    ]),
    http = plain,
    request_body(HelperConnectionRequest),
    responses(
        (status = 400, description = "kind or mode is not recognised"),
        (status = 404, description = "Agent not found"),
    ),
)]
impl Command for SetAgentHelperConnection {
    type Output = AgentHelperConnections;

    async fn execute(self, ctx: &Ctx) -> Result<AgentHelperConnections, CommandError> {
        let kind = HelperConnectionKind::parse(&self.req.kind)
            .ok_or_else(|| CommandError::bad_request("kind must be github, slack or mcp"))?;
        let mode = HelperMode::parse(&self.req.mode)
            .ok_or_else(|| CommandError::bad_request("mode must be inherit or own"))?;
        let agent = load_agent(ctx, &self.agent_id).await?;
        ctx.db
            .set_agent_helper_connection_mode(
                ctx.org_id(),
                agent.id.uuid(),
                kind.as_str(),
                mode.as_str(),
            )
            .await?;
        settings_for(&ctx.db, ctx.org_id(), &agent).await
    }
}
