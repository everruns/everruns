// Harness commands: read-only.
//
// Decision (2026-12-18 harness redesign): harnesses are code-only presets
// addressed by name (Base, Conversation, Worker, Coding). There is nothing to
// create, edit, copy, adopt or delete; what a custom harness used to add is
// written into the agent (see setup/org_init/fold_custom.rs). These commands
// list and show the presets. inventory::submit! auto-registers them for the
// MCP catalog and the CLI.

use super::HARNESS_VIEW;
use super::queries as q;
use crate::domains::common::*;
use crate::domains::harnesses::record::Harness;
use serde::Deserialize;
use utoipa::ToSchema;

// ============================================================================
// ListHarnesses
// ============================================================================

/// List the harness presets.
#[derive(Debug, Default, Deserialize, ToSchema, serde::Serialize)]
pub struct ListHarnesses {}

#[command(
    name = "list_harnesses",
    category = "harnesses",
    description = "List the harness presets an agent or session can run on: base, conversation, worker and coding.",
    method = "GET",
    path = "/v1/platform/harnesses",
    policy = HARNESS_VIEW,
    cli = CliRoute::new(&["harnesses"], "list").with_examples(&[CliExample::new("See which harness presets an agent can run on", "everruns harnesses list",)]),
)]
impl Command for ListHarnesses {
    type Output = Vec<Harness>;

    fn output_schema() -> serde_json::Value {
        array_output_schema(output_schema_for::<Harness>())
    }

    fn output_shape() -> &'static str {
        "array"
    }

    async fn execute(self, ctx: &Ctx) -> Result<Vec<Harness>, CommandError> {
        let mut rows = Vec::new();
        for name in q::preset_names() {
            if let Some(row) = ctx
                .db
                .get_harness_by_name(ctx.org_id(), name)
                .await?
                .filter(|row| row.is_built_in)
            {
                rows.push(row);
            }
        }
        q::load_harnesses_list(&ctx.db, rows)
            .await
            .map_err(classify_anyhow)
    }
}

// ============================================================================
// GetHarness
// ============================================================================

/// Show one harness preset by name.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetHarness {
    /// Preset name: `base`, `conversation`, `worker` or `coding`.
    pub id: String,
}

#[command(
    name = "get_harness",
    category = "harnesses",
    description = "Show one harness preset (base, conversation, worker or coding) with its capabilities.",
    method = "GET",
    path = "/v1/platform/harnesses/{id}",
    policy = HARNESS_VIEW,
    positional = "id",
    cli = CliRoute::new(&["harnesses"], "get").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Show what the Worker harness gives an agent", "everruns harnesses get worker",)]),
)]
impl Command for GetHarness {
    type Output = Harness;

    async fn execute(self, ctx: &Ctx) -> Result<Harness, CommandError> {
        let id = q::preset_id(&ctx.db, ctx.org_id(), &self.id).await?;
        q::get_by_id(&ctx.db, ctx.org_id(), id)
            .await?
            .ok_or_else(|| CommandError::not_found("Harness"))
    }
}
