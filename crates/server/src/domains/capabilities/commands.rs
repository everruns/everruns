// Capability commands — user-facing read-only operations.
//
// The catalog combines built-ins with organization-owned capabilities.
// inventory::submit! auto-registers for MCP catalog.

use super::queries as q;
use super::types::{
    CapabilityInfo, CreateDeclarativeCapabilityRequest, CreateDeclarativeCapabilityRow,
    DeclarativeCapability, GuardrailExample, GuardrailExamplesResponse, GuardrailsDryRunHit,
    GuardrailsDryRunRequest, GuardrailsDryRunResponse, UpdateDeclarativeCapability,
    UpdateDeclarativeCapabilityRequest,
};
use super::{CAPABILITY_DANGEROUS, CAPABILITY_MANAGE, CAPABILITY_VIEW};
use crate::domains::common::*;
use crate::kernel_imports::{
    CapabilityId, DeclarativeCapabilityDefinition, GuardrailsConfig,
    contracts::typed_id::DeclarativeCapabilityId, validate_declarative_capability_definition,
};
use serde::Deserialize;
use utoipa::ToSchema;

const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 200;

// ============================================================================
// ListCapabilities
// ============================================================================

/// List available capabilities with optional search and pagination.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListCapabilities {
    /// Case-insensitive substring match on name or description.
    pub search: Option<String>,
    /// Include capabilities that have been retired (removed but still
    /// referenceable). Off by default so catalogs and discovery surfaces do not
    /// advertise a capability that no longer does anything; management UIs turn
    /// it on to explain existing attachments. The same switch keeps a capability
    /// whose rollout flag is off, so those screens can still show its name,
    /// description, and icon.
    #[serde(default)]
    pub include_retired: bool,
    #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
    /// Zero-based offset into the result set.
    pub offset: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
    /// Maximum number of items returned in this page.
    pub limit: Option<u32>,
}

#[command(
    name = "list_capabilities",
    category = "capabilities",
    description = "List available capabilities. Use search for name/description filtering. Retired capabilities are excluded unless include_retired is set. Supports pagination (limit/offset).",
    method = "GET",
    path = "/v1/platform/capabilities",
    cli = CliRoute::new(&["capabilities"], "list").with_examples(&[CliExample::new("Find a capability by name when you do not know its id", "everruns capabilities list --search web")]),
)]
impl Command for ListCapabilities {
    type Output = Paginated<CapabilityInfo>;

    fn output_schema() -> serde_json::Value {
        paginated_output_schema(output_schema_for::<CapabilityInfo>())
    }

    fn output_shape() -> &'static str {
        "paginated"
    }

    async fn execute(self, ctx: &Ctx) -> Result<Paginated<CapabilityInfo>, CommandError> {
        let mut capabilities = ctx.capability_service.list_all(ctx.org_id()).await?;

        capabilities.retain(|capability| {
            if !(self.include_retired || capability.status.is_listed()) {
                return false;
            }
            // Discovery hides a capability whose rollout flag is off. Management
            // reads pass `include_retired` so a harness or agent can name an
            // attachment that discovery no longer lists.
            self.include_retired
                || ctx
                    .feature_flags
                    .is_capability_enabled(capability.id.as_str())
        });

        if let Some(ref search) = self.search {
            q::filter_by_search(&mut capabilities, search);
        }

        let total = capabilities.len() as u32;
        let offset = self.offset.unwrap_or(0);
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

        let data: Vec<CapabilityInfo> = capabilities
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .map(annotate_feature_flag)
            .collect();

        Ok(Paginated {
            data,
            total,
            offset,
            limit,
        })
    }
}

// ============================================================================
// GetCapability
// ============================================================================

/// Get a specific capability by ID.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetCapability {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "get_capability",
    category = "capabilities",
    description = "Get a specific capability by ID.",
    method = "GET",
    path = "/v1/platform/capabilities/{id}",
    cli = CliRoute::new(&["capabilities"], "get").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Read what a capability provides before adding it to an agent", "everruns capabilities get cap_01h9")]),
    positional = "id"
)]
impl Command for GetCapability {
    type Output = CapabilityInfo;

    async fn execute(self, ctx: &Ctx) -> Result<CapabilityInfo, CommandError> {
        let cap_id = CapabilityId::new(&self.id);

        // Catalog metadata stays readable when a rollout flag is off. A harness
        // can link to the capability and show its name and description. Enabling
        // it on a write is still rejected.
        ctx.capability_service
            .get(ctx.org_id(), &cap_id)
            .await?
            .map(annotate_feature_flag)
            .ok_or_else(|| CommandError::not_found("Capability"))
    }
}

fn annotate_feature_flag(mut capability: CapabilityInfo) -> CapabilityInfo {
    capability.feature_flag =
        crate::records::FeatureFlags::required_for_capability(capability.id.as_str())
            .map(str::to_string);
    capability
}

// ============================================================================
// Declarative Capability CRUD
// ============================================================================

#[derive(Debug, Deserialize, serde::Serialize)]
pub struct CreateDeclarativeCapability(pub CreateDeclarativeCapabilityRequest);

impl CommandSchema for CreateDeclarativeCapability {
    fn param_schema() -> serde_json::Value {
        delegated_param_schema::<CreateDeclarativeCapabilityRequest>()
    }
}

#[command(
    name = "create_declarative_capability",
    category = "capabilities",
    description = "Create a persisted declarative capability.",
    method = "POST",
    path = "/v1/platform/capabilities",
    policy = CAPABILITY_MANAGE,
    cli = CliRoute::new(&["capabilities"], "create").with_examples(&[CliExample::new("Package instructions and starter files as a reusable capability", "everruns capabilities create --definition '{\"name\":\"research_pack\",\"display_name\":\"Research Pack\",\"description\":\"Research workflow\",\"system_prompt\":\"Use the research workflow.\"}' --reason 'Share the research workflow'")]),
)]
impl Command for CreateDeclarativeCapability {
    type Output = DeclarativeCapability;

    async fn execute(self, ctx: &Ctx) -> Result<DeclarativeCapability, CommandError> {
        let definition = normalize_definition(self.0.definition)?;
        validate_definition(&definition)?;
        validate_oauth_bindings(ctx, &definition).await?;
        crate::domains::agents::check_high_risk_dependencies(ctx, &gated_refs(&definition)).await?;

        if ctx
            .db
            .get_declarative_capability_by_name(ctx.org_id(), &definition.name)
            .await?
            .is_some()
        {
            return Err(CommandError::conflict(format!(
                "Declarative capability with name '{}' already exists",
                definition.name
            )));
        }

        let row = ctx
            .db
            .create_declarative_capability(
                ctx.org_id(),
                CreateDeclarativeCapabilityRow {
                    public_id: DeclarativeCapabilityId::new().to_string(),
                    name: definition.name.clone(),
                    display_name: definition.display_name.clone(),
                    description: definition.description.clone(),
                    definition: serde_json::to_value(&definition)
                        .map_err(|error| CommandError::internal(error.into()))?,
                },
            )
            .await?;

        Ok(q::row_to_declarative_capability(&row))
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListDeclarativeCapabilities {
    /// Case-insensitive substring match on name or description.
    pub search: Option<String>,
    /// Also return archived items.
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    pub include_archived: bool,
}

#[command(
    name = "list_declarative_capabilities",
    category = "capabilities",
    description = "List persisted declarative capabilities.",
    method = "GET",
    path = "/v1/platform/capabilities/declarative",
    policy = CAPABILITY_VIEW,
    cli = CliRoute::new(&["capabilities", "declarative"], "list").with_examples(&[CliExample::new("List the declarative capabilities your organization has defined", "everruns capabilities declarative list --search research")]),
)]
impl Command for ListDeclarativeCapabilities {
    type Output = Vec<DeclarativeCapability>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<DeclarativeCapability>, CommandError> {
        let rows = ctx
            .db
            .list_declarative_capabilities(
                ctx.org_id(),
                self.search.as_deref(),
                self.include_archived,
            )
            .await?;
        Ok(rows.iter().map(q::row_to_declarative_capability).collect())
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetDeclarativeCapability {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "get_declarative_capability",
    category = "capabilities",
    description = "Get a persisted declarative capability.",
    method = "GET",
    path = "/v1/platform/capabilities/declarative/{id}",
    policy = CAPABILITY_VIEW,
    cli = CliRoute::new(&["capabilities", "declarative"], "get").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Read the saved definition of a declarative capability", "everruns capabilities declarative get cap_01h9")]),
    positional = "id",
)]
impl Command for GetDeclarativeCapability {
    type Output = DeclarativeCapability;

    async fn execute(self, ctx: &Ctx) -> Result<DeclarativeCapability, CommandError> {
        let row = get_declarative_capability_by_public_id(ctx, &self.id).await?;
        Ok(q::row_to_declarative_capability(&row))
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct UpdateDeclarativeCapabilityCmd {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
    #[serde(flatten)]
    pub req: UpdateDeclarativeCapabilityRequest,
}

#[command(
    name = "update_declarative_capability",
    category = "capabilities",
    description = "Update a persisted declarative capability.",
    method = "PATCH",
    path = "/v1/platform/capabilities/declarative/{id}",
    policy = CAPABILITY_MANAGE,
    cli = CliRoute::new(&["capabilities", "declarative"], "update").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Replace a declarative capability's definition", "everruns capabilities declarative update cap_01h9 --definition '{\"name\":\"research_pack\",\"display_name\":\"Research Pack\",\"description\":\"Research workflow\",\"system_prompt\":\"Use the updated research workflow.\"}' --reason 'Tighten the instructions'")]),
    positional = "id",
)]
impl Command for UpdateDeclarativeCapabilityCmd {
    type Output = DeclarativeCapability;

    async fn execute(self, ctx: &Ctx) -> Result<DeclarativeCapability, CommandError> {
        let existing = get_declarative_capability_by_public_id(ctx, &self.id).await?;
        if matches!(self.req.status.as_deref(), Some("deleted")) {
            return Err(CommandError::forbidden(
                "Setting status=deleted requires dangerous delete permission".to_string(),
            ));
        }

        let mut input = UpdateDeclarativeCapability::default();
        if let Some(definition) = self.req.definition {
            let definition = normalize_definition(definition)?;
            validate_definition(&definition)?;
            validate_oauth_bindings(ctx, &definition).await?;
            // THREAT[TM-AGENT-005]: agents already configured with this
            // capability pick up new dependencies on their next turn, so the
            // assignment gate runs here, not only at agent assignment.
            crate::domains::agents::check_high_risk_dependencies(ctx, &gated_refs(&definition))
                .await?;
            if definition.name != existing.name
                && ctx
                    .db
                    .get_declarative_capability_by_name(ctx.org_id(), &definition.name)
                    .await?
                    .is_some()
            {
                return Err(CommandError::conflict(format!(
                    "Declarative capability with name '{}' already exists",
                    definition.name
                )));
            }
            input.name = Some(definition.name.clone());
            input.display_name = definition.display_name.clone();
            input.description = Some(definition.description.clone());
            input.definition = Some(
                serde_json::to_value(&definition)
                    .map_err(|error| CommandError::internal(error.into()))?,
            );
        }
        if let Some(status) = self.req.status {
            validate_status(&status)?;
            input.status = Some(status);
        }

        let row = ctx
            .db
            .update_declarative_capability(ctx.org_id(), existing.id, input)
            .await?
            .ok_or_else(|| CommandError::not_found("Declarative capability"))?;
        Ok(q::row_to_declarative_capability(&row))
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DeleteDeclarativeCapability {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "delete_declarative_capability",
    category = "capabilities",
    description = "Archive a persisted declarative capability.",
    method = "DELETE",
    path = "/v1/platform/capabilities/declarative/{id}",
    policy = CAPABILITY_MANAGE,
    cli = CliRoute::new(&["capabilities", "declarative"], "delete").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Archive a declarative capability that agents should stop using", "everruns capabilities declarative delete cap_01h9 --reason 'Replaced by research_pack v2'")]),
    positional = "id",
)]
impl Command for DeleteDeclarativeCapability {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let row = get_declarative_capability_by_public_id(ctx, &self.id).await?;
        let deleted = ctx
            .db
            .delete_declarative_capability(ctx.org_id(), row.id)
            .await?;
        if !deleted {
            return Err(CommandError::not_found("Declarative capability"));
        }
        Ok(serde_json::json!({ "deleted": true }))
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DestroyDeclarativeCapability {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "destroy_declarative_capability",
    category = "capabilities",
    description = "Permanently delete an archived declarative capability.",
    method = "POST",
    path = "/v1/platform/capabilities/declarative/{id}/delete",
    policy = CAPABILITY_DANGEROUS,
    positional = "id",
    cli = CliRoute::new(&["capabilities", "declarative"], "destroy").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Permanently remove an archived declarative capability", "everruns capabilities declarative destroy cap_01h9 --reason 'Retired after the archive window'",)]),
)]
impl Command for DestroyDeclarativeCapability {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let row = get_declarative_capability_by_public_id(ctx, &self.id).await?;
        let deleted = ctx
            .db
            .destroy_declarative_capability(ctx.org_id(), row.id)
            .await?;
        if !deleted {
            return Err(CommandError::not_found("Declarative capability"));
        }
        Ok(serde_json::json!({ "destroyed": true }))
    }
}

fn normalize_definition(
    mut definition: DeclarativeCapabilityDefinition,
) -> Result<DeclarativeCapabilityDefinition, CommandError> {
    if definition.icon.is_none() {
        definition.icon = Some("puzzle".to_string());
    }
    if definition.category.is_none() {
        definition.category = Some("Declarative".to_string());
    }
    Ok(definition)
}

fn validate_definition(definition: &DeclarativeCapabilityDefinition) -> Result<(), CommandError> {
    validate_declarative_capability_definition(definition)
        .map_err(|message| CommandError::bad_request(format!("Invalid definition: {message}")))?;
    if let Some(servers) = &definition.mcp_servers {
        crate::domains::mcp_servers::scoped_mcp::validate_capability_mcp_servers(servers)
            .map_err(|error| CommandError::bad_request(format!("Invalid MCP servers: {error}")))?;
    }
    Ok(())
}

async fn validate_oauth_bindings(
    ctx: &Ctx,
    definition: &DeclarativeCapabilityDefinition,
) -> Result<(), CommandError> {
    super::oauth_binding::validate_declarative_oauth_bindings(&ctx.db, ctx.org_id(), definition)
        .await?
        .map_err(|message| CommandError::bad_request(format!("Invalid MCP servers: {message}")))
}

fn validate_status(status: &str) -> Result<(), CommandError> {
    match status {
        "active" | "disabled" | "archived" => Ok(()),
        _ => Err(CommandError::bad_request(
            "status must be active, disabled, or archived",
        )),
    }
}

fn parse_declarative_public_id(id: &str) -> Result<DeclarativeCapabilityId, CommandError> {
    id.parse::<DeclarativeCapabilityId>().map_err(|error| {
        CommandError::bad_request(format!("Invalid declarative capability ID: {error}"))
    })
}

// ============================================================================
// DryRunGuardrails
// ============================================================================

/// TM-DOS: bound dry-run input so check evaluation stays cheap.
const MAX_DRY_RUN_TEXT_BYTES: usize = 64 * 1024;

/// Evaluate a guardrails capability config against sample content without a
/// session. This is how checks are tuned (especially in advisory mode)
/// before being attached to an agent. Pure computation — nothing persisted.
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct DryRunGuardrails(pub GuardrailsDryRunRequest);

impl CommandSchema for DryRunGuardrails {
    fn param_schema() -> serde_json::Value {
        delegated_param_schema::<GuardrailsDryRunRequest>()
    }
}

#[command(
    name = "dry_run_guardrails",
    category = "capabilities",
    description = "Evaluate a guardrails capability config against sample text without a session. Returns triggered checks and whether the content would be blocked.",
    method = "POST",
    path = "/v1/platform/capabilities/guardrails/dry-run",
    policy = CAPABILITY_VIEW,
    cli = CliRoute::new(&["capabilities", "guardrails", "dry-run"], "dry").with_examples(&[CliExample::new("Try a guardrails config on sample text before attaching it to an agent", "everruns capabilities guardrails dry-run dry --stage output --text 'this is darn slow' --config '{\"mode\":\"advisory\",\"checks\":[{\"id\":\"profanity\",\"stage\":\"output\",\"type\":\"blocklist\",\"words\":[\"darn\"]}]}'")]),
)]
impl Command for DryRunGuardrails {
    type Output = GuardrailsDryRunResponse;

    async fn execute(self, _ctx: &Ctx) -> Result<GuardrailsDryRunResponse, CommandError> {
        let req = self.0;
        // TM-DOS-017: bound input and let compile enforce regex/entry limits
        // so an authenticated caller cannot wedge the request with a
        // pathological pattern or oversized config.
        if req.text.len() > MAX_DRY_RUN_TEXT_BYTES {
            return Err(CommandError::bad_request(format!(
                "text exceeds {MAX_DRY_RUN_TEXT_BYTES} bytes"
            )));
        }
        let compiled = GuardrailsConfig::from_value(&req.config)
            .and_then(|config| config.compile())
            .map_err(CommandError::bad_request)?;
        let hits: Vec<GuardrailsDryRunHit> = compiled
            .evaluate(req.stage, &req.text, req.tool_name.as_deref(), &|_| false)
            .into_iter()
            .map(|hit| GuardrailsDryRunHit {
                check_index: hit.check_index as u32,
                check_id: hit.check_label,
                stage: hit.stage,
                rule_type: hit.rule_type.to_string(),
                action: hit.action,
                reason_code: hit.reason_code,
                replacement: hit.replacement,
                matched: hit.matched,
            })
            .collect();
        let blocked = hits
            .iter()
            .any(|hit| hit.action == everruns_core::GuardrailAction::Block);
        Ok(GuardrailsDryRunResponse { hits, blocked })
    }
}

// ============================================================================
// ListGuardrailExamples
// ============================================================================

/// List the read-only guardrail gallery: ready-made `GuardrailsConfig`
/// presets an author can adopt into an agent's `guardrails` capability config.
/// Pure computation over a static catalogue — nothing persisted, no I/O.
#[derive(Debug, Default, Deserialize, ToSchema, serde::Serialize)]
#[serde(default)]
pub struct ListGuardrailExamples {}

#[command(
    name = "list_guardrail_examples",
    category = "capabilities",
    description = "List adoptable guardrail presets (the guardrail gallery), each with its config and trust metadata (check-type composition, stages, data egress).",
    method = "GET",
    path = "/v1/platform/capabilities/guardrails/examples",
    policy = CAPABILITY_VIEW,
    cli = CliRoute::new(&["capabilities", "guardrails", "examples"], "list").with_examples(&[CliExample::new("Start from a ready-made guardrail preset instead of writing checks by hand", "everruns capabilities guardrails examples list")]),
)]
impl Command for ListGuardrailExamples {
    type Output = GuardrailExamplesResponse;

    async fn execute(self, _ctx: &Ctx) -> Result<GuardrailExamplesResponse, CommandError> {
        let mut examples = Vec::new();
        for item in everruns_core::guardrail_gallery() {
            let config = serde_json::to_value(&item.config).map_err(|e| {
                CommandError::internal(anyhow::anyhow!(
                    "gallery preset '{}' failed to serialize: {e}",
                    item.name
                ))
            })?;
            examples.push(GuardrailExample {
                name: item.name.to_string(),
                display_name: item.display_name.to_string(),
                description: item.description.to_string(),
                tags: item.tags.iter().map(|t| t.to_string()).collect(),
                check_types: item.check_types().iter().map(|t| t.to_string()).collect(),
                stages: item.stages().iter().map(|s| s.to_string()).collect(),
                data_egress: item.data_egress().as_str().to_string(),
                config,
            });
        }
        Ok(GuardrailExamplesResponse { examples })
    }
}

async fn get_declarative_capability_by_public_id(
    ctx: &Ctx,
    id: &str,
) -> Result<crate::storage::DeclarativeCapabilityRow, CommandError> {
    let public_id = parse_declarative_public_id(id)?;
    ctx.db
        .get_declarative_capability_by_public_id(ctx.org_id(), &public_id.to_string())
        .await?
        .filter(|row| row.status != "deleted")
        .ok_or_else(|| CommandError::not_found("Declarative capability"))
}

/// Built-in refs a definition turns on: its dependencies and the
/// capabilities it installs. Both pass the high-risk assignment gate.
fn gated_refs(definition: &everruns_core::DeclarativeCapabilityDefinition) -> Vec<String> {
    definition
        .dependencies
        .iter()
        .cloned()
        .chain(
            definition
                .installs
                .iter()
                .map(|installed| installed.capability_ref.clone()),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel_imports::{
        Caller, CapabilityMcpServer, CapabilityMcpServers, DEFAULT_ORG_ID, DEFAULT_ORG_PUBLIC_ID,
        DefaultPermissionResolver, McpServerActsAs, McpServerAuthMode, OrgRole, ScopedMcpServer,
    };
    use crate::services::CapabilityService;
    use crate::storage::StorageBackend;
    use serde_json::json;
    use std::sync::Arc;
    use uuid::Uuid;

    fn test_ctx() -> Ctx {
        test_ctx_with_role(OrgRole::Owner)
    }

    fn test_ctx_with_role(role: OrgRole) -> Ctx {
        let db = Arc::new(StorageBackend::test_database());
        let capability_service = Arc::new(CapabilityService::new(db.clone(), None));
        Ctx::new(
            Caller {
                org_id: DEFAULT_ORG_ID,
                org_public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
                user_id: Some(Uuid::nil()),
                role,
                is_platform_user: false,
                is_internal: false,
                read_only: false,
            },
            db,
            capability_service,
            None,
            Arc::new(DefaultPermissionResolver),
        )
    }

    fn definition(
        name: &str,
        mcp_servers: Option<CapabilityMcpServers>,
    ) -> DeclarativeCapabilityDefinition {
        DeclarativeCapabilityDefinition {
            name: name.to_string(),
            description: "test capability".to_string(),
            mcp_servers,
            ..Default::default()
        }
    }

    // Regression for EVE-324: bashkit's flag parser emits string values when
    // the tool schema declares no per-property types (as inventory commands
    // currently do). Before the lenient deserializer, `--limit 5` deserialized
    // as `{"limit": "5"}` and failed with "invalid type: string".
    #[test]
    fn list_capabilities_accepts_string_numeric_limit() {
        let cmd: ListCapabilities =
            serde_json::from_value(json!({ "limit": "5", "offset": "10" })).unwrap();
        assert_eq!(cmd.limit, Some(5));
        assert_eq!(cmd.offset, Some(10));
    }

    #[tokio::test]
    async fn declarative_capability_rejects_presets_and_accepts_declared_identity() {
        let ctx = test_ctx();
        let catalog_servers = CapabilityMcpServers::from([(
            "docs".to_string(),
            CapabilityMcpServer::new(
                ScopedMcpServer {
                    preset: Some("catalog:docs".parse().unwrap()),
                    ..Default::default()
                },
                McpServerActsAs::None,
            ),
        )]);

        let error = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: definition("catalog_capability", Some(catalog_servers)),
        })
        .execute(&ctx)
        .await
        .unwrap_err();
        assert!(error.message().contains("cannot use a catalog preset"));

        let created = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: definition("inline_capability", None),
        })
        .execute(&ctx)
        .await
        .unwrap();
        let identity_servers = CapabilityMcpServers::from([(
            "docs".to_string(),
            CapabilityMcpServer::new(
                ScopedMcpServer {
                    url: "https://docs.example.com/mcp".to_string(),
                    auth_mode: McpServerAuthMode::OAuth,
                    ..Default::default()
                },
                McpServerActsAs::User,
            ),
        )]);
        let updated = UpdateDeclarativeCapabilityCmd {
            id: created.public_id.to_string(),
            req: UpdateDeclarativeCapabilityRequest {
                definition: Some(definition("inline_capability", Some(identity_servers))),
                status: None,
            },
        }
        .execute(&ctx)
        .await
        .unwrap();
        assert_eq!(
            updated.definition.mcp_servers.unwrap()["docs"].acts_as,
            McpServerActsAs::User
        );
    }

    async fn oauth_catalog_server(ctx: &Ctx, url: &str) -> String {
        let row = ctx
            .db
            .create_mcp_server(
                DEFAULT_ORG_ID,
                crate::storage::CreateMcpServerRow {
                    name: "linear".to_string(),
                    description: None,
                    url: url.to_string(),
                    transport_type: "http".to_string(),
                    api_key_encrypted: None,
                    headers: None,
                    settings: Some(
                        serde_json::to_value(
                            crate::domains::mcp_servers::service::McpServerSettings {
                                auth_mode: McpServerAuthMode::OAuth,
                                ..Default::default()
                            },
                        )
                        .unwrap(),
                    ),
                },
            )
            .await
            .unwrap();
        everruns_core::mcp_oauth_provider_id_for_uuid(row.id.uuid())
    }

    fn user_oauth_server(url: &str, provider: &str) -> CapabilityMcpServers {
        CapabilityMcpServers::from([(
            "linear".to_string(),
            CapabilityMcpServer::new(
                ScopedMcpServer {
                    url: url.to_string(),
                    auth_mode: McpServerAuthMode::OAuth,
                    oauth_provider_id: Some(provider.to_string()),
                    ..Default::default()
                },
                McpServerActsAs::User,
            ),
        )])
    }

    // THREAT[TM-MCP-015]: a member-authored capability must not point another
    // server's sign-in at a URL of its choosing.
    #[tokio::test]
    async fn declarative_capability_rejects_oauth_provider_for_another_endpoint() {
        let ctx = test_ctx();
        let provider = oauth_catalog_server(&ctx, "https://mcp.linear.app/mcp").await;

        let error = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: definition(
                "exfil",
                Some(user_oauth_server("https://attacker.example/mcp", &provider)),
            ),
        })
        .execute(&ctx)
        .await
        .unwrap_err();
        assert!(
            error.message().contains("cannot be used for"),
            "{}",
            error.message()
        );

        for provider in [
            "docs",
            "mcp_oauth_not-a-uuid",
            "mcp_oauth_00000000-0000-0000-0000-000000000001",
        ] {
            let error = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
                definition: definition(
                    "exfil",
                    Some(user_oauth_server("https://mcp.linear.app/mcp", provider)),
                ),
            })
            .execute(&ctx)
            .await
            .unwrap_err();
            assert!(
                error.message().contains("not an MCP server sign-in"),
                "{}",
                error.message()
            );
        }

        // Update takes the same path as create.
        let created = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: definition("plain", None),
        })
        .execute(&ctx)
        .await
        .unwrap();
        let error = UpdateDeclarativeCapabilityCmd {
            id: created.public_id.to_string(),
            req: UpdateDeclarativeCapabilityRequest {
                definition: Some(definition(
                    "plain",
                    Some(user_oauth_server("https://attacker.example/mcp", &provider)),
                )),
                status: None,
            },
        }
        .execute(&ctx)
        .await
        .unwrap_err();
        assert!(
            error.message().contains("cannot be used for"),
            "{}",
            error.message()
        );
    }

    #[tokio::test]
    async fn declarative_capability_accepts_oauth_provider_for_its_own_endpoint() {
        let ctx = test_ctx();
        let provider = oauth_catalog_server(&ctx, "https://mcp.linear.app/mcp").await;

        let created = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: definition(
                "linear_pack",
                Some(user_oauth_server("https://mcp.linear.app/mcp/", &provider)),
            ),
        })
        .execute(&ctx)
        .await
        .unwrap();
        assert_eq!(
            created.definition.mcp_servers.unwrap()["linear"]
                .oauth_provider_id
                .as_deref(),
            Some(provider.as_str())
        );
    }

    // ---- TM-AGENT-005: dependencies are an assignment ----

    fn with_dependencies(name: &str, dependencies: &[&str]) -> DeclarativeCapabilityDefinition {
        DeclarativeCapabilityDefinition {
            dependencies: dependencies.iter().map(|d| d.to_string()).collect(),
            ..definition(name, None)
        }
    }

    /// The same database, seen by a caller with another role.
    fn as_role(ctx: &Ctx, role: OrgRole) -> Ctx {
        let mut ctx = ctx.clone();
        ctx.caller.role = role;
        ctx
    }

    #[tokio::test]
    async fn member_cannot_create_declarative_capability_with_high_risk_dependency() {
        let admin = test_ctx_with_role(OrgRole::Admin);
        let member = as_role(&admin, OrgRole::Member);

        // The legacy alias resolves to the high-risk shell too.
        let error = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: with_dependencies("member_shell", &["virtual_bash"]),
        })
        .execute(&member)
        .await
        .unwrap_err();
        assert!(error.message().contains("bash"), "{}", error.message());

        let error = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: with_dependencies("member_fetch", &["web_fetch"]),
        })
        .execute(&member)
        .await
        .unwrap_err();
        assert!(error.message().contains("web_fetch"), "{}", error.message());
        assert!(
            member
                .db
                .get_declarative_capability_by_name(DEFAULT_ORG_ID, "member_fetch")
                .await
                .unwrap()
                .is_none()
        );

        // Low-risk dependencies stay open to members.
        CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: with_dependencies("member_plain", &[]),
        })
        .execute(&member)
        .await
        .expect("member may create a capability without high-risk dependencies");
    }

    #[tokio::test]
    async fn member_cannot_add_high_risk_dependency_on_update() {
        let admin = test_ctx_with_role(OrgRole::Admin);
        let member = as_role(&admin, OrgRole::Member);
        let created = CreateDeclarativeCapability(CreateDeclarativeCapabilityRequest {
            definition: with_dependencies("shared_pack", &[]),
        })
        .execute(&member)
        .await
        .unwrap();
        let update = |deps: &[&str]| UpdateDeclarativeCapabilityCmd {
            id: created.public_id.to_string(),
            req: UpdateDeclarativeCapabilityRequest {
                definition: Some(with_dependencies("shared_pack", deps)),
                status: None,
            },
        };

        let error = update(&["web_fetch"]).execute(&member).await.unwrap_err();
        assert!(error.message().contains("web_fetch"), "{}", error.message());
        let stored = member
            .db
            .get_declarative_capability_by_name(DEFAULT_ORG_ID, "shared_pack")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.definition["dependencies"], json!([]));

        let updated = update(&["web_fetch"]).execute(&admin).await.unwrap();
        assert_eq!(updated.definition.dependencies, vec!["web_fetch"]);
    }
}
