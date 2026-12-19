// Agent preview resolves the same harness and agent overlays as execution.

use super::queries as q;
use crate::domains::common::*;
use crate::kernel_imports::{
    AgentCapabilityConfig, InitialFile, ScopedMcpServers, contracts::tool_types::ToolDefinition,
};
use everruns_contracts::typed_id::{AgentId, HarnessId};
use serde::Deserialize;
use utoipa::ToSchema;

// ============================================================================
// PreviewAgent
// ============================================================================

/// Preview the final agent shape with capabilities applied.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct PreviewAgent {
    /// Harness to layer beneath this draft, already resolved from its name.
    /// Omit to preview the agent layer alone.
    #[serde(skip)]
    #[schema(ignore)]
    pub harness_id: Option<HarnessId>,
    /// Harness preset to layer beneath this draft (`base`, `conversation`,
    /// `worker` or `coding`). Omit to preview the agent layer alone.
    #[serde(default, alias = "harness_name")]
    pub harness: Option<String>,
    #[serde(default)]
    pub initial_files: Vec<InitialFile>,
    pub system_prompt: Option<String>,
    #[serde(default)]
    #[schema(value_type = Vec<crate::records::CapabilityRefSchema>)]
    pub capabilities: Vec<AgentCapabilityConfig>,
    #[serde(default)]
    pub tools: Vec<ToolDefinition>,
    #[serde(default)]
    pub mcp_servers: ScopedMcpServers,
    /// Saved agent this draft edits. Enables checks that depend on the agent's
    /// channels and harness, which the draft itself does not carry.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, serde::Serialize)]
pub struct AgentPreview {
    pub features: Vec<String>,
    pub initial_files: Vec<InitialFile>,
    pub system_prompt: String,
    pub tools: Vec<ToolDefinition>,
    /// Advisory tier-1 findings about the previewed config.
    pub findings: Vec<super::checks::Finding>,
    /// The harness layer beneath the draft, parents folded in: what the
    /// agent page's Advanced, Runtime section shows as inherited.
    pub harness_capabilities: Vec<AgentCapabilityConfig>,
}

#[command(
    name = "preview_agent",
    category = "agents",
    description = "Preview the final agent shape with capabilities applied.",
    method = "POST",
    path = "/v1/platform/agents/preview",
    policy = crate::domains::agents::AGENT_VIEW,
    read_only = true,
    cli = CliRoute::new(&["agents"], "preview").with_examples(&[CliExample::new("See the prompt a draft configuration would produce, without creating it", "everruns agents preview --system-prompt 'Triage incoming issues'",)]),
)]
impl Command for PreviewAgent {
    type Output = AgentPreview;

    async fn execute(self, ctx: &Ctx) -> Result<AgentPreview, CommandError> {
        let authored_prompt = self.system_prompt.clone().unwrap_or_default();
        // The agent's own list, before the harness merge, for the checks that
        // compare the two layers.
        let agent_capabilities = self.capabilities.clone();
        let mut harness_capabilities = None;
        let draft = everruns_core::AgentConfigOverlay {
            system_prompt: self.system_prompt,
            capabilities: self.capabilities,
            initial_files: self.initial_files,
            mcp_servers: self.mcp_servers,
            ..Default::default()
        };
        // Use execution's merge semantics, including live parent inheritance and
        // agent config overrides, rather than reconstructing inheritance in the UI.
        if self.harness_id.is_some() || self.harness.is_some() {
            // THREAT[TM-AUTHZ-008]: Inherited config has its own read permission,
            // checked before the name is resolved so a denied caller learns nothing.
            crate::domains::harnesses::HARNESS_VIEW
                .evaluate_with(ctx.permission_resolver.as_ref(), &ctx.caller)
                .map_err(|error| CommandError::forbidden(error.message))?;
        }
        let harness_id = match (self.harness_id, self.harness.as_deref()) {
            (Some(id), _) => Some(id),
            (None, Some(name)) => Some(
                crate::domains::harnesses::queries::preset_id(&ctx.db, ctx.org_id(), name).await?,
            ),
            (None, None) => None,
        };
        let mut effective = if let Some(harness_id) = harness_id {
            let harness = crate::domains::harnesses::queries::resolve_effective(
                &ctx.db,
                ctx.org_id(),
                harness_id,
            )
            .await?
            .ok_or_else(|| CommandError::not_found("Harness"))?;
            let inherited = everruns_core::AgentConfigOverlay::from(&harness);
            harness_capabilities = Some(inherited.capabilities.clone());
            inherited.merge(draft)
        } else {
            draft
        };
        effective.capabilities = q::ensure_file_system_capability(
            effective.capabilities,
            !effective.initial_files.is_empty(),
        );
        crate::domains::mcp_servers::scoped_mcp::validate_scoped_mcp_servers_for_org(
            &ctx.db,
            ctx.org_id(),
            &effective.mcp_servers,
        )
        .await?;
        let preview = ctx
            .capability_service
            .preview_with_features(
                ctx.org_id(),
                &effective.system_prompt.unwrap_or_default(),
                &effective.capabilities,
            )
            .await?;
        let prompt = preview.system_prompt;
        let mut tools = preview.tools;
        // Tools that no capability contributes: the duplicate web search check
        // matches these by name, capabilities declare their own search.
        let mut external_tools =
            crate::domains::mcp_servers::scoped_mcp::build_materialized_scoped_mcp_tool_definitions(
                &ctx.db,
                ctx.org_id(),
                &effective.mcp_servers,
                None,
                None,
                ctx.capability_service.egress_service().as_ref(),
            )
            .await?;
        external_tools.extend(self.tools);
        tools.extend(external_tools.iter().cloned());
        // Apply org rule config (phase 4): override built-in severities/enabled
        // and run custom declarative rules. Defaults to no-op when unconfigured.
        let rule_config = super::check_rules::load_effective_config(&ctx.db, ctx.org_id()).await;
        let mut builtin = super::checks::run_builtin_checks(
            &authored_prompt,
            &prompt,
            &effective.capabilities,
            &tools,
        );
        builtin.extend(super::checks::check_superseded_capabilities(
            &effective.capabilities,
            ctx.capability_service.registry(),
        ));
        builtin.extend(super::checks::check_duplicate_web_search(
            &effective.capabilities,
            ctx.capability_service.registry(),
            &external_tools,
        ));
        if let Some(harness_capabilities) = &harness_capabilities {
            builtin.extend(super::checks::check_repeats_harness(
                &agent_capabilities,
                harness_capabilities,
                ctx.capability_service.registry(),
            ));
            builtin.extend(super::checks::check_workspace_on_chat_harness(
                &agent_capabilities,
                harness_capabilities,
                ctx.capability_service.registry(),
            ));
        }
        if let Some(agent_id) = self.agent_id {
            builtin.extend(
                saved_agent_checks(ctx, agent_id, harness_id, &effective.capabilities).await?,
            );
        }
        let mut findings = super::checks::apply_rule_overrides(builtin, &rule_config.overrides);
        findings.extend(super::checks::run_declarative_rules(
            &rule_config.declarative,
            &prompt,
        ));
        Ok(AgentPreview {
            features: preview.features,
            initial_files: effective.initial_files,
            system_prompt: prompt,
            tools,
            findings,
            harness_capabilities: harness_capabilities.unwrap_or_default(),
        })
    }
}

/// Checks that need the saved agent: its channels and, when the draft did not
/// name a harness, the harness the agent runs on.
async fn saved_agent_checks(
    ctx: &Ctx,
    agent_id: AgentId,
    draft_harness: Option<HarnessId>,
    draft_capabilities: &[AgentCapabilityConfig],
) -> Result<Vec<super::checks::Finding>, CommandError> {
    let Some(agent) = ctx
        .db
        .get_agent_by_public_id(ctx.org_id(), &agent_id.to_string())
        .await?
    else {
        return Ok(Vec::new());
    };
    let has_slack_channel = ctx
        .db
        .list_agent_channels(ctx.org_id(), agent.id.uuid())
        .await?
        .iter()
        .any(|channel| channel.channel_type == "slack");
    if !has_slack_channel {
        return Ok(Vec::new());
    }
    let mut capabilities = draft_capabilities.to_vec();
    if draft_harness.is_none() {
        capabilities.extend(
            crate::domains::harnesses::queries::get_capabilities(
                &ctx.db,
                ctx.org_id(),
                agent.harness_id.uuid(),
            )
            .await?,
        );
    }
    Ok(super::checks::check_slack_without_reactions(
        has_slack_channel,
        &capabilities,
    ))
}
