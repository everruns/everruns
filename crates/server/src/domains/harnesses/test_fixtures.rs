// Test fixture: write a custom harness row.
//
// Harnesses are code-only presets now and the API cannot create one. Orgs that
// predate the change still have custom rows until startup folds them into
// their agents (setup/org_init/fold_custom.rs), and sessions keep resolving
// whatever row they point at. Tests that exercise those paths create rows here.

use super::queries as q;
use super::record::Harness;
use super::types::CreateHarnessRequest;
use crate::domains::common::{CommandError, Ctx};
use crate::storage::CreateHarnessRow;

/// Create a custom harness row the way the retired `create_harness` command did.
pub struct CreateHarness(pub CreateHarnessRequest);

impl CreateHarness {
    pub async fn execute(self, ctx: &Ctx) -> Result<Harness, CommandError> {
        let req = self.0;
        let caps = q::ensure_file_system_capability(
            req.capabilities.clone(),
            !req.initial_files.is_empty(),
        );
        let input = CreateHarnessRow {
            name: req.name,
            localizations: req.localizations.clone(),
            display_name: req.display_name,
            icon: None,
            description: req.description,
            intro_markdown: req.intro_markdown,
            short_description: req.short_description,
            starters: serde_json::to_value(&req.starters).unwrap_or(serde_json::json!([])),
            system_prompt: req.system_prompt.filter(|s| !s.trim().is_empty()),
            parent_harness_id: req.parent_harness_id,
            default_model_id: req.default_model_id,
            tags: req.tags,
            initial_files: serde_json::to_value(&req.initial_files).unwrap_or_default(),
            mcp_servers: serde_json::to_value(&req.mcp_servers).unwrap_or_default(),
            network_access: req
                .network_access
                .as_ref()
                .map(|na| serde_json::to_value(na).unwrap_or_default()),
            embedder_metadata: serde_json::to_value(&req.embedder_metadata).unwrap_or_default(),
            is_built_in: false,
        };
        let row = ctx.db.create_harness(ctx.org_id(), input).await?;
        ctx.db
            .set_harness_capabilities(row.id.uuid(), q::cap_tuples(&caps))
            .await?;
        Ok(q::row_to_harness(row, caps))
    }
}
