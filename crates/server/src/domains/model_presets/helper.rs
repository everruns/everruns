// Helper model resolution: turns the helper key a spawn named into one of the
// organization's models for the child session
// (knowledge/foundations/model-presets.md, "Helper models").
//
// Decision: resolution happens on the control plane when the child session is
// created, not in the tool, so every plane resolves the same way and a target
// can only land on a usable model of the org's own catalog. `None` means the
// child takes the ordinary turn resolution (its agent's model or preset, then
// org defaults), which for `same` without an explicit parent choice is
// exactly what the parent runs on.

use super::types::*;
use crate::domains::messages::types::MessageRole;
use crate::domains::organizations::model_defaults::{ModelDefaultRole as Role, ModelSelection};
use crate::storage::{ModelWithProviderRow, SessionRow, StorageBackend};
use anyhow::Result;
use everruns_contracts::runtime::helper_models::{
    CatalogModel, CatalogPreset, HelperCatalog, resolve_helper_model,
};
use everruns_contracts::typed_id::ModelId;
use everruns_core::helper_models::{HelperModelTarget, SpawnHelperModel};

/// Recent message events read to find the parent's latest per-message model.
const PARENT_MESSAGE_WINDOW: i32 = 200;

fn usable(model: &ModelWithProviderRow) -> bool {
    crate::domains::organizations::research_model::usable(model)
}

/// The model the person explicitly chose for the parent: the latest user
/// message override, else the session model. `None` when the parent runs on
/// its agent's or the org's default.
pub async fn parent_explicit_model(
    db: &StorageBackend,
    parent: &SessionRow,
) -> Result<Option<ModelId>> {
    let events = db
        .list_message_events_limited(parent.id, Some(PARENT_MESSAGE_WINDOW))
        .await?;
    for event in events.iter().rev() {
        let Ok(message) = crate::domains::messages::service::MessageService::event_to_message(
            parent.id.uuid(),
            &event.data,
            &event.event_type,
            event.sequence,
        ) else {
            continue;
        };
        if message.role == MessageRole::User {
            return Ok(message
                .controls
                .and_then(|controls| controls.model_id)
                .or(parent.model_id));
        }
    }
    Ok(parent.model_id)
}

/// The organization default for a job (the Defaults tab).
async fn org_job_selection(
    db: &StorageBackend,
    org: i64,
    job: ModelJob,
) -> Result<Option<ModelSelection>> {
    let role = match job {
        ModelJob::Default => Role::Default,
        ModelJob::Small => Role::Small,
        ModelJob::Coding => Role::Coding,
        ModelJob::Research => Role::Research,
        ModelJob::Chat => {
            if let Some(id) = db
                .get_organization_settings(org)
                .await?
                .and_then(|settings| settings.chat_model_id)
            {
                return Ok(Some(ModelSelection::explicit(id)));
            }
            Role::Default
        }
        ModelJob::Decision => return Ok(None),
    };
    ModelSelection::job(db, org, role).await
}

/// The model the parent most likely runs on, for picking another provider.
async fn parent_effective_model(
    db: &StorageBackend,
    org_id: i64,
    parent: &SessionRow,
) -> Result<Option<ModelId>> {
    if let Some(id) = parent_explicit_model(db, parent).await? {
        return Ok(Some(id));
    }
    Ok(
        crate::domains::organizations::model_defaults::session_selection(db, org_id, parent)
            .await?
            .catalog_id(),
    )
}

fn job_name(job: ModelJob) -> String {
    serde_json::to_value(job)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The organization's helper model catalog: every model, every preset
/// (built-ins first, then custom) and the job defaults. A data plane gets
/// the same catalog pushed (`data_plane::org_settings`), so both planes
/// resolve a helper key with one function.
pub async fn catalog(db: &StorageBackend, org_id: i64) -> Result<HelperCatalog> {
    let models = db.list_all_models(org_id).await?;
    let mut presets = super::service::all_presets(db, org_id, &models).await?;
    let mut defaults = std::collections::BTreeMap::new();
    let mut default_request_defaults = std::collections::BTreeMap::new();
    for job in ModelJob::ALL {
        if let Some(selection) = org_job_selection(db, org_id, job).await?
            && let Some((id, binding)) = selection.binding(db, org_id).await?
        {
            let job = job_name(job);
            if !binding.request_defaults.is_empty() {
                default_request_defaults.insert(job.clone(), binding.request_defaults);
            }
            defaults.insert(job, id.to_string());
        }
    }
    Ok(HelperCatalog {
        models: models
            .iter()
            .map(|model| CatalogModel {
                id: model.id.to_string(),
                provider: everruns_contracts::runtime_provider::ProviderKey::new(
                    &model.provider_name,
                )
                .as_str()
                .to_string(),
                provider_type: model.provider_type.clone(),
                model: model.model_id.clone(),
                usable: usable(model),
            })
            .collect(),
        presets: presets
            .drain(..)
            .map(|preset| CatalogPreset {
                provider_type: (preset.kind == ModelPresetKind::Provider)
                    .then(|| preset.provider_type.clone().unwrap_or_default()),
                jobs: ModelJob::ALL
                    .into_iter()
                    .filter_map(|job| Some((job_name(job), preset.jobs.get(job)?.to_string())))
                    .collect(),
                id: preset.id,
            })
            .collect(),
        default_request_defaults,
        defaults,
    })
}

/// Resolve a spawn's helper model to a model of the organization.
pub async fn resolve(
    db: &StorageBackend,
    org_id: i64,
    parent: &SessionRow,
    helper: &SpawnHelperModel,
) -> Result<Option<ModelId>> {
    Ok(resolve_bound(db, org_id, parent, helper)
        .await?
        .map(|(id, _)| id))
}

/// Freeze a spawned helper's exact binding, so recovery does not reselect tuning.
pub async fn resolve_bound(
    db: &StorageBackend,
    org_id: i64,
    parent: &SessionRow,
    helper: &SpawnHelperModel,
) -> Result<Option<(ModelId, everruns_contracts::ModelBinding)>> {
    if helper.target == HelperModelTarget::Same {
        let events = db
            .list_message_events_limited(parent.id, Some(PARENT_MESSAGE_WINDOW))
            .await?;
        let mut controls = None;
        for event in events.iter().rev() {
            let Ok(message) = crate::domains::messages::service::MessageService::event_to_message(
                parent.id.uuid(),
                &event.data,
                &event.event_type,
                event.sequence,
            ) else {
                continue;
            };
            if message.role == MessageRole::User {
                controls = message.controls;
                break;
            }
        }
        let explicit_model = controls
            .as_ref()
            .and_then(|controls| controls.model_id)
            .or(parent.model_id);
        if explicit_model.is_none()
            && controls
                .as_ref()
                .and_then(|controls| controls.reasoning.as_ref())
                .is_none()
        {
            // An inherited model stays inherited, so later defaults reach this child too.
            return Ok(None);
        }
        let selection =
            crate::domains::organizations::model_defaults::session_selection(db, org_id, parent)
                .await?;
        let selection = match explicit_model {
            Some(id) if selection.catalog_id() != Some(id) => ModelSelection::explicit(id),
            _ => selection,
        };
        let mut bound = selection.binding(db, org_id).await?;
        if let Some(reasoning) = controls.and_then(|controls| controls.reasoning)
            && let Some((_, binding)) = bound.as_mut()
        {
            binding.request_defaults.reasoning_effort = reasoning.effort;
        }
        return Ok(bound);
    }
    let agent = match parent.agent_id {
        Some(id) => db
            .get_agent(org_id, id)
            .await?
            .map(|row| crate::storage::row_to_agent(row, Vec::new())),
        None => None,
    };
    let catalog = catalog(db, org_id).await?;
    let preset = agent
        .as_ref()
        .and_then(|agent| agent.model_preset.as_deref());
    let parent_provider = if matches!(helper.target, HelperModelTarget::OtherProvider { .. }) {
        parent_effective_model(db, org_id, parent)
            .await?
            .and_then(|id| catalog.model(&id.to_string()))
            .map(|model| model.provider_type.as_str())
    } else {
        None
    };
    let Some(model) = resolve_helper_model(&catalog, &helper.target, preset, parent_provider)
    else {
        return Ok(None);
    };
    let binding = everruns_contracts::runtime::helper_models::resolve_helper_binding(
        &catalog,
        &helper.target,
        preset,
        parent_provider,
    );
    let id = model.id.parse::<ModelId>()?;
    Ok(binding.map(|binding| (id, binding)))
}
