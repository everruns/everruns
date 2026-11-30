//! Organization job policy resolves to the same credential-free binding used by Framework hosts.

use crate::domains::common::{CommandError, Ctx};
use crate::storage::{ModelWithProviderRow, OrganizationSettingsRow, StorageBackend};
use everruns_contracts::{ModelBinding, ModelRequestDefaults, ModelSpec, typed_id::ModelId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelDefaultRole {
    Default,
    Small,
    Coding,
    Research,
}

impl ModelDefaultRole {
    pub fn model_id(self, settings: &OrganizationSettingsRow) -> Option<ModelId> {
        match self {
            Self::Default => settings.default_model_id,
            Self::Small => settings.small_model_id,
            Self::Coding => settings.coding_model_id,
            Self::Research => settings.research_model_id,
        }
    }

    pub fn defaults(self, settings: &OrganizationSettingsRow) -> ModelRequestDefaults {
        match self {
            Self::Default => settings.default_model_request_defaults.0,
            Self::Small => settings.small_model_request_defaults.0,
            Self::Coding => settings.coding_model_request_defaults.0,
            Self::Research => settings.research_model_request_defaults.0,
        }
    }
}

/// An explicit pin has no organization tuning, even when it names the same model.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelSelection {
    pub model_id: Option<ModelId>,
    pub request_defaults: ModelRequestDefaults,
    fallback_model_id: Option<ModelId>,
    fallback_is_explicit: bool,
}

impl ModelSelection {
    pub fn explicit(model_id: ModelId) -> Self {
        Self {
            model_id: Some(model_id),
            ..Self::default()
        }
    }

    /// Resolve the role's identity and tuning from one settings snapshot.
    pub async fn job(
        db: &StorageBackend,
        org: i64,
        role: ModelDefaultRole,
    ) -> anyhow::Result<Option<Self>> {
        let settings = db.get_organization_settings(org).await?;
        let id = match role {
            ModelDefaultRole::Default => None,
            ModelDefaultRole::Research => {
                super::research_model::research_model_for_settings(db, org, settings.as_ref())
                    .await?
            }
            _ => settings
                .as_ref()
                .and_then(|settings| role.model_id(settings)),
        };
        if role == ModelDefaultRole::Small && id.is_none() {
            return Ok(None);
        }
        Ok(Some(Self::from_settings(org, role, id, settings.as_ref())))
    }

    pub(super) fn from_settings(
        org: i64,
        role: ModelDefaultRole,
        model_id: Option<ModelId>,
        settings: Option<&OrganizationSettingsRow>,
    ) -> Self {
        let mut defaults = settings
            .map(|settings| role.defaults(settings))
            .unwrap_or_default();
        if model_id.is_none()
            && defaults.is_empty()
            && matches!(role, ModelDefaultRole::Coding | ModelDefaultRole::Research)
        {
            defaults = settings
                .map(|settings| settings.default_model_request_defaults.0)
                .unwrap_or_default();
        }
        let fallback_model_id = settings
            .and_then(|settings| settings.default_model_id)
            .or_else(|| crate::platform::platform_default_model_id(org).map(ModelId::from_uuid));
        Self {
            model_id,
            request_defaults: defaults,
            fallback_model_id,
            fallback_is_explicit: settings
                .is_some_and(|settings| settings.default_model_id.is_some()),
        }
    }

    pub fn catalog_id(&self) -> Option<ModelId> {
        self.model_id.or(self.fallback_model_id)
    }

    pub async fn with_session_id(
        self,
        db: &StorageBackend,
        org: i64,
        id: everruns_contracts::typed_id::SessionId,
    ) -> anyhow::Result<Self> {
        if self.model_id.is_none() {
            return Ok(self);
        }
        match db.get_session(org, id).await? {
            Some(session) => self.with_session(db, org, &session).await,
            None => Ok(self),
        }
    }

    /// Reuse a helper's durable defaults only while its exact account/model remains selected.
    pub async fn with_session(
        self,
        db: &StorageBackend,
        org: i64,
        session: &crate::storage::SessionRow,
    ) -> anyhow::Result<Self> {
        let Some(binding) = session.helper_model_binding.as_ref() else {
            return Ok(self);
        };
        if session.model_id.is_none() || session.model_id != self.model_id {
            return Ok(self);
        }
        let Some(id) = self.model_id else {
            return Ok(self);
        };
        let Some(row) = db.get_model_with_provider(org, id.uuid()).await? else {
            return Ok(self);
        };
        let spec = ModelSpec::on(row.provider_name.as_str(), &row.model_id);
        Ok(match binding.defaults_for(&spec) {
            Some(defaults) => Self {
                request_defaults: defaults,
                ..self
            },
            None => self,
        })
    }

    /// Workers resolve model controls by persisted provider ID; use that same identity
    /// here so a message repeating its model retains the bound request defaults.
    pub async fn binding_for_execution(
        self,
        db: &StorageBackend,
        org: i64,
    ) -> everruns_contracts::error::Result<Option<(ModelId, ModelBinding)>> {
        let row = match self.catalog_id() {
            Some(id) => db
                .get_model_with_provider(org, id.uuid())
                .await
                .map_err(|error| {
                    everruns_contracts::error::AgentLoopError::store(error.to_string())
                })?,
            None => None,
        }
        .filter(|row| row.enabled && row.provider_status == "active");
        // An unconfigured platform fallback must still allow context inspection.
        // Explicit pins and saved tuning must never redirect to another selection.
        if row.is_none()
            && (self.model_id.is_some()
                || self.fallback_is_explicit
                || !self.request_defaults.is_empty())
        {
            return Err(everruns_contracts::error::AgentLoopError::model_not_configured());
        }
        Ok(row.map(|row| {
            let defaults = supported_defaults(&row, self.request_defaults);
            (
                row.id,
                ModelBinding::from(ModelSpec::on(row.provider_id.to_string(), row.model_id))
                    .with_request_defaults(defaults),
            )
        }))
    }

    /// A valid input-message override can recover an unavailable saved selection.
    /// Only consult that invocation's input after the baseline fails; never read
    /// a later turn's controls or silently redirect to the organization default.
    pub async fn binding_for_invocation(
        self,
        db: &StorageBackend,
        org: i64,
        session: everruns_contracts::typed_id::SessionId,
        input: Option<everruns_contracts::typed_id::MessageId>,
    ) -> everruns_contracts::error::Result<Option<(ModelId, ModelBinding)>> {
        use everruns_contracts::error::AgentLoopError;
        use futures::TryStreamExt;
        let result = self.binding_for_execution(db, org).await;
        if !matches!(&result, Err(AgentLoopError::ModelNotConfigured)) {
            return result;
        }
        let Some(input) = input else { return result };
        let mut events = db.message_events_by_id(session, input);
        while let Some(event) = events
            .try_next()
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))?
        {
            if event.event_type != "input.message" {
                continue;
            }
            let Ok(message) = crate::domains::messages::service::MessageService::event_to_message(
                session.uuid(),
                &event.data,
                &event.event_type,
                event.sequence,
            ) else {
                continue;
            };
            if let Some(id) = message.controls.and_then(|controls| controls.model_id) {
                // Release the lookup connection before another catalog read.
                drop(events);
                return Self::explicit(id).binding_for_execution(db, org).await;
            }
            break;
        }
        result
    }

    pub async fn binding(
        self,
        db: &StorageBackend,
        org: i64,
    ) -> anyhow::Result<Option<(ModelId, ModelBinding)>> {
        let row = match self.catalog_id() {
            Some(id) => db.get_model_with_provider(org, id.uuid()).await?,
            None => None,
        }
        .filter(|row| row.enabled && row.provider_status == "active");
        Ok(row.map(|row| {
            let defaults = supported_defaults(&row, self.request_defaults);
            (
                row.id,
                ModelBinding::from(ModelSpec::on(row.provider_name, row.model_id))
                    .with_request_defaults(defaults),
            )
        }))
    }
}

/// Discovery may change after a preference is saved. Never send a stale level.
pub fn supported_defaults(
    row: &ModelWithProviderRow,
    defaults: ModelRequestDefaults,
) -> ModelRequestDefaults {
    let Some(effort) = defaults.reasoning_effort else {
        return defaults;
    };
    let supported = crate::domains::models::catalog::profile(row.provider_metadata.as_ref())
        .filter(|profile| profile.reasoning)
        .and_then(|profile| profile.reasoning_effort)
        .is_some_and(|config| config.values.iter().any(|value| value.value == effort));
    if supported {
        defaults
    } else {
        ModelRequestDefaults::default()
    }
}

type ModelDefaultChange<'a> = (
    ModelDefaultRole,
    Option<Option<ModelId>>,
    &'a mut Option<Option<ModelRequestDefaults>>,
);

// THREAT[TM-LLM-052]: validate tenant-scoped identity and tuning before either is saved.
pub async fn validate_changes(
    ctx: &Ctx,
    org: i64,
    changes: [ModelDefaultChange<'_>; 4],
) -> Result<(), CommandError> {
    if !changes
        .iter()
        .any(|(_, model, defaults)| model.is_some() || defaults.is_some())
    {
        return Ok(());
    }
    crate::domains::models::LLM_MODEL_MANAGE
        .evaluate_with(ctx.permission_resolver.as_ref(), &ctx.caller)
        .map_err(|error| CommandError::forbidden(error.message))?;
    let settings = ctx.db.get_organization_settings(org).await?;
    let default_model = changes
        .iter()
        .find(|(role, _, _)| *role == ModelDefaultRole::Default)
        .and_then(|(_, model, _)| *model)
        .unwrap_or_else(|| {
            settings
                .as_ref()
                .and_then(|settings| settings.default_model_id)
        })
        .map(|id| id.uuid())
        .or_else(|| crate::platform::platform_default_model_id(org));
    for (role, model_change, defaults_change) in changes {
        let old_model = settings
            .as_ref()
            .and_then(|settings| role.model_id(settings));
        if model_change.is_some_and(|model| model != old_model) && defaults_change.is_none() {
            // A model-only API update must not carry the previous model's effort.
            *defaults_change = Some(None);
        }
        let Some(Some(defaults)) = *defaults_change else {
            continue;
        };
        if defaults.is_empty() {
            continue;
        }
        let selected_id = match model_change.unwrap_or(old_model) {
            Some(id) => Some(id.uuid()),
            None => match role {
                ModelDefaultRole::Research => super::research_model::automatic_pick(
                    &ctx.driver_registry,
                    &ctx.db.list_all_models(org).await?,
                )
                .map(|id| id.uuid())
                .or(default_model),
                ModelDefaultRole::Default | ModelDefaultRole::Coding => default_model,
                ModelDefaultRole::Small => None,
            },
        };
        let selected = match selected_id {
            Some(id) => ctx.db.get_model_with_provider(org, id).await?,
            None => None,
        };
        if selected
            .as_ref()
            .is_none_or(|row| supported_defaults(row, defaults) != defaults)
        {
            return Err(CommandError::bad_request(format!(
                "{role:?} model does not support the selected reasoning level"
            )));
        }
    }
    Ok(())
}

/// Resolve the same low-precedence model binding as an ordinary session turn.
pub async fn session_selection(
    db: &StorageBackend,
    org: i64,
    session: &crate::storage::SessionRow,
) -> anyhow::Result<ModelSelection> {
    let agent = match session.agent_id {
        Some(id) => db
            .get_agent(org, id)
            .await?
            .map(|row| crate::storage::row_to_agent(row, Vec::new())),
        None => None,
    };
    let harness_id = match session.harness_id {
        Some(id) => id,
        None => crate::setup::org_init::base_harness_id(db, org).await?,
    };
    let harness =
        crate::domains::harnesses::queries::resolve_effective(db, org, harness_id).await?;
    super::research_model::turn_model_selection(
        db,
        org,
        session.model_id,
        agent.as_ref(),
        harness.as_ref().map(|harness| harness.name.as_str()),
        harness
            .as_ref()
            .and_then(|harness| harness.default_model_id),
    )
    .await?
    .with_session(db, org, session)
    .await
}
