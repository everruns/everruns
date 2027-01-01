// LLM Provider service for business logic
//
// On create/update/delete, the LLM resolver cache is invalidated so that
// subsequent model resolutions pick up the new provider config.

use crate::domains::providers::record::Provider;
use crate::errors::{BadRequestError, ConflictError};
use crate::kernel_imports::{
    Caller, Permission, Policy, Rule, contracts::provider::DriverId,
    contracts::provider::ProviderStatus,
};
use crate::services::ProviderResolverService;
use crate::storage::{
    CreateProviderRow, EncryptionService, ProviderRow, StorageBackend, UpdateProvider,
};
use anyhow::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::provider::{
    ProviderRequestHeader, ProviderRequestOptions, ProviderTraceConfig,
};
use everruns_contracts::url_validation::validate_safe_url;
use reqwest::Url;
use std::sync::Arc;
use tracing::error;
use uuid::Uuid;

use crate::domains::providers::types::{CreateProviderRequest, UpdateProviderRequest};

pub const LLM_PROVIDER_VIEW: Policy = Policy {
    id: "provider.view",
    rules: &[Rule::UserHasPermission(Permission::OrgModelsView)],
};
pub const LLM_PROVIDER_MANAGE: Policy = Policy {
    id: "provider.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgModelsManage)],
};

pub struct ProviderService {
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    provider_resolver: Option<Arc<ProviderResolverService>>,
}

impl ProviderService {
    pub fn new(db: Arc<StorageBackend>, encryption: Option<Arc<EncryptionService>>) -> Self {
        Self {
            db,
            encryption,
            provider_resolver: None,
        }
    }

    pub fn with_resolver(
        db: Arc<StorageBackend>,
        encryption: Option<Arc<EncryptionService>>,
        resolver: Arc<ProviderResolverService>,
    ) -> Self {
        Self {
            db,
            encryption,
            provider_resolver: Some(resolver),
        }
    }

    /// The resolver this service invalidates, so commands that resolve an
    /// org's models read the same cache.
    pub fn resolver(&self) -> Option<Arc<ProviderResolverService>> {
        self.provider_resolver.clone()
    }

    fn validate_api(&self, driver: &DriverId, api: Option<&str>) -> Result<()> {
        let Some(api) = api.filter(|api| *api != "default") else {
            return Ok(());
        };
        let result = if let Some(resolver) = &self.provider_resolver {
            resolver.validate_api(driver, api)
        } else {
            let registry = crate::worker_runtime::create_driver_registry();
            registry
                .descriptor(driver)
                .ok_or_else(|| BadRequestError::new("Provider driver is not registered"))?
                .validate_api(Some(api))
                .map_err(Into::into)
        };
        result.map_err(|error| BadRequestError::new(error.to_string()).into())
    }

    /// Invalidate resolver cache after provider mutation, and bring an org
    /// on a data plane up to date (its providers travel as connections).
    async fn invalidate_resolver_cache(&self, org_id: i64) {
        if let Some(ref resolver) = self.provider_resolver {
            resolver.invalidate_cache(org_id).await;
        }
        let mut cp = crate::domains::data_plane::ControlPlane::from_env(self.db.clone());
        if self.encryption.is_some() {
            cp.encryption = self.encryption.clone();
        }
        crate::domains::data_plane::providers::sync_logged(&cp, org_id).await;
    }

    pub async fn create(&self, caller: &Caller, req: CreateProviderRequest) -> Result<Provider> {
        validate_provider_type(&req.provider_type)?;
        self.validate_api(&req.provider_type, req.api.as_deref())?;
        validate_provider_base_url(req.provider_type.clone(), req.base_url.as_deref())?;
        validate_trace_config(req.trace.as_ref())?;
        validate_request_options(req.request_options.as_ref())?;
        self.ensure_unique_name(caller, &req.name, None).await?;

        // Encrypt API key if provided
        let api_key_encrypted = if let Some(api_key) = &req.api_key {
            let encryption = self
                .encryption
                .as_ref()
                .ok_or_else(crate::domains::common::encryption_not_configured)?;
            Some(encryption.encrypt_string(api_key)?)
        } else {
            None
        };

        // Persist only the explicit overrides; driver defaults are applied on
        // read.
        let mut settings_map = serde_json::Map::new();
        if let Some(api) = &req.api {
            settings_map.insert("api".into(), serde_json::json!(api));
        }
        if let Some(trace) = req.trace.as_ref() {
            settings_map.insert("trace".to_string(), serde_json::to_value(trace)?);
        }
        if let Some(request_options) = req.request_options.as_ref() {
            settings_map.insert(
                "request_options".to_string(),
                serde_json::to_value(request_options)?,
            );
        }
        if req.provider_type.as_str() == "chatgpt" {
            anyhow::ensure!(
                req.api_key.is_none() && req.credentials.is_none() && req.base_url.is_none(),
                "ChatGPT credentials must be connected through sign-in"
            );
            settings_map.insert(
                "chatgpt".into(),
                crate::domains::user_connections::chatgpt::initial_settings(
                    self.db.clone(),
                    caller,
                )
                .await?,
            );
        }
        let settings =
            (!settings_map.is_empty()).then_some(serde_json::Value::Object(settings_map));

        let input = CreateProviderRow {
            name: req.name,
            provider_type: req.provider_type.to_string(),
            base_url: req.base_url,
            api_key_encrypted,
            settings,
        };

        let row = self.db.create_provider(caller.org_id, input).await?;
        self.invalidate_resolver_cache(caller.org_id).await;
        Ok(Self::row_to_provider(&row))
    }

    /// Provider names are unique per org, compared case-insensitively over the
    /// providers the caller can see. Several instances of one driver (two Azure
    /// resources) are allowed, so the name is what tells them apart: model
    /// pickers render `Model (Provider name)`. Personal providers another member
    /// owns are invisible here, so they never block a name. Rows created before
    /// this check may already share a name; only create and rename enforce it.
    async fn ensure_unique_name(
        &self,
        caller: &Caller,
        name: &str,
        exclude: Option<Uuid>,
    ) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(BadRequestError::new("Provider name cannot be empty").into());
        }
        let taken = self
            .db
            .list_providers(caller.org_id)
            .await?
            .iter()
            .filter(|row| crate::domains::user_connections::chatgpt::visible(&row.settings, caller))
            .filter(|row| exclude != Some(row.id.uuid()))
            .any(|row| row.name.trim().eq_ignore_ascii_case(name));
        if taken {
            return Err(ConflictError::new(format!(
                "A provider named '{name}' already exists. Provider names must be unique."
            ))
            .with_code(&everruns_contracts::error_codes::PROVIDER_NAME_TAKEN)
            .into());
        }
        Ok(())
    }

    pub async fn get(&self, caller: &Caller, id: Uuid) -> Result<Option<Provider>> {
        // EVE-417: log the underlying DB error with org/provider context so
        // operators can diagnose the org-scoped read failures that surface
        // through MCP as a structured `internal: <message>` (and previously as
        // an opaque `callback failed`). The error still propagates unchanged.
        let row = self
            .db
            .get_provider(caller.org_id, id)
            .await
            .inspect_err(|err| {
                error!(
                    org_id = caller.org_id,
                    provider_id = %id,
                    error = %err.with_causes(),
                    "Failed to read llm provider"
                );
            })?;
        Ok(row
            .as_ref()
            .filter(|row| crate::domains::user_connections::chatgpt::visible(&row.settings, caller))
            .map(Self::row_to_provider))
    }

    pub async fn list(&self, caller: &Caller) -> Result<Vec<Provider>> {
        // EVE-417: same diagnostic logging as `get`. List failures here are
        // the most common path for org-scoped MCP read regressions.
        let rows = self
            .db
            .list_providers(caller.org_id)
            .await
            .inspect_err(|err| {
                error!(
                    org_id = caller.org_id,
                    error = %err.with_causes(),
                    "Failed to list llm providers"
                );
            })?;
        Ok(rows
            .iter()
            .filter(|row| crate::domains::user_connections::chatgpt::visible(&row.settings, caller))
            .map(Self::row_to_provider)
            .collect())
    }

    pub async fn update(
        &self,
        caller: &Caller,
        id: Uuid,
        req: UpdateProviderRequest,
    ) -> Result<Option<Provider>> {
        let existing = match self.db.get_provider(caller.org_id, id).await? {
            Some(row) => row,
            None => return Ok(None),
        };

        anyhow::ensure!(
            crate::domains::user_connections::chatgpt::visible(&existing.settings, caller),
            "Provider not found"
        );
        if existing.provider_type == "chatgpt"
            || req
                .provider_type
                .as_ref()
                .is_some_and(|t| t.as_str() == "chatgpt")
        {
            anyhow::ensure!(
                req.api_key.is_none()
                    && req.credentials.is_none()
                    && req.provider_type.is_none()
                    && req.base_url.is_none()
                    && req.request_options.is_none(),
                "ChatGPT connection authentication and endpoint are managed by sign-in"
            );
        }

        // EVE-810 / TM-AUTHZ: a host-managed provider is owned by the embedder.
        // Refuse tenant edits (credentials, base_url, status) with a 403 so a
        // user with `provider.manage` cannot break a row the host is responsible
        // for. `PolicyError` maps to Forbidden at the command boundary.
        if existing.managed {
            return Err(everruns_core::PolicyError::denied(
                "provider_managed",
                "This provider is managed by the host and cannot be modified.",
            )
            .into());
        }

        let provider_type = req
            .provider_type
            .clone()
            .unwrap_or_else(|| existing.provider_type.parse().unwrap_or(DriverId::OpenAI));
        validate_provider_type(&provider_type)?;
        let stored_api = crate::services::provider_resolver::provider_api(&existing.settings)?;
        self.validate_api(&provider_type, req.api.as_deref().or(stored_api.as_deref()))?;
        let base_url = req.base_url.as_deref().or(existing.base_url.as_deref());
        validate_provider_base_url(provider_type, base_url)?;
        validate_trace_config(req.trace.as_ref())?;
        validate_request_options(req.request_options.as_ref())?;
        if let Some(name) = req.name.as_deref() {
            self.ensure_unique_name(caller, name, Some(id)).await?;
        }

        // Encrypt API key if provided
        let api_key_encrypted = if let Some(api_key) = &req.api_key {
            let encryption = self
                .encryption
                .as_ref()
                .ok_or_else(crate::domains::common::encryption_not_configured)?;
            Some(encryption.encrypt_string(api_key)?)
        } else {
            None
        };

        // Merge the supplied overrides into existing settings, preserving any
        // other settings keys. `None` on both leaves settings untouched
        // (COALESCE in storage).
        let settings = (req.trace.is_some() || req.request_options.is_some() || req.api.is_some())
            .then(|| {
                let mut merged = existing.settings.clone();
                if !merged.is_object() {
                    merged = serde_json::json!({});
                }
                if let Some(api) = &req.api {
                    merged["api"] = serde_json::json!(api);
                }
                if let Some(trace) = req.trace.as_ref() {
                    merged["trace"] =
                        serde_json::to_value(trace).unwrap_or(serde_json::Value::Null);
                }
                if let Some(request_options) = req.request_options.as_ref() {
                    let stored = crate::services::provider_resolver::provider_request_options(
                        &existing.settings,
                    );
                    let options = merge_request_options(&stored, request_options);
                    merged["request_options"] =
                        serde_json::to_value(&options).unwrap_or(serde_json::Value::Null);
                }
                merged
            });

        let input = UpdateProvider {
            name: req.name,
            provider_type: req.provider_type.map(|t| t.to_string()),
            base_url: req.base_url,
            api_key_encrypted,
            status: req.status.map(|s| match s {
                ProviderStatus::Active => "active".to_string(),
                ProviderStatus::Disabled => "disabled".to_string(),
            }),
            settings,
        };

        let row = self.db.update_provider(caller.org_id, id, input).await?;
        if row.is_some() {
            self.invalidate_resolver_cache(caller.org_id).await;
        }
        Ok(row.as_ref().map(Self::row_to_provider))
    }

    /// Record that the caller reviewed this provider's discovered models.
    /// Allowed on host-managed providers too: the host owns the credential and
    /// catalog, while choosing which models to enable stays with the org.
    pub async fn mark_models_reviewed(&self, caller: &Caller, id: Uuid) -> Result<bool> {
        let Some(existing) = self.db.get_provider(caller.org_id, id).await? else {
            return Ok(false);
        };
        if !crate::domains::user_connections::chatgpt::visible(&existing.settings, caller) {
            return Ok(false);
        }
        self.db
            .mark_provider_models_reviewed(caller.org_id, id)
            .await
    }

    pub async fn delete(&self, caller: &Caller, id: Uuid) -> Result<bool> {
        // EVE-810 / TM-AUTHZ: refuse deletion of a host-managed provider. Fetch
        // first so the managed check runs before any mutation; a missing row
        // falls through to `delete_provider` returning false (404 at the command
        // boundary), preserving existing not-found semantics.
        if let Some(existing) = self.db.get_provider(caller.org_id, id).await?
            && existing.managed
        {
            return Err(everruns_core::PolicyError::denied(
                "provider_managed",
                "This provider is managed by the host and cannot be deleted.",
            )
            .into());
        }

        if let Some(row) = self.db.get_provider(caller.org_id, id).await? {
            anyhow::ensure!(
                crate::domains::user_connections::chatgpt::visible(&row.settings, caller),
                "Provider not found"
            );
            if row.provider_type == "chatgpt" {
                crate::domains::user_connections::chatgpt::cancel_attempt(caller.org_id, row.id)
                    .await;
                crate::domains::user_connections::chatgpt::disconnect(
                    &crate::domains::user_connections::chatgpt::store(
                        self.db.clone(),
                        self.encryption.clone(),
                        caller.org_id,
                        row.id,
                    )?,
                )
                .await?;
            }
        }
        let deleted = self.db.delete_provider(caller.org_id, id).await?;
        if deleted {
            self.invalidate_resolver_cache(caller.org_id).await;
        }
        Ok(deleted)
    }

    fn row_to_provider(row: &ProviderRow) -> Provider {
        let provider_type = row.provider_type.parse().unwrap_or(DriverId::OpenAI);
        // api_key_set reflects the database only. The tenant resolver is
        // fail-closed and never reads process env at execution time (EVE-511),
        // so reporting an env-derived key here would mislead the UI. In
        // single-tenant/dev deployments DEFAULT_*_API_KEY values are
        // materialized into the provider row at startup (see
        // `seed::seed_default_provider_keys_from_env`), which sets
        // `row.api_key_set` through the normal path.
        let api_key_set = row.api_key_set;
        let trace = resolve_trace_config(&provider_type, &row.settings);
        // Header values can contain gateway credentials, and `provider.view` is
        // a member-level permission while `provider.manage` is not: without
        // this, every org member could read a value only an admin could set.
        // Runtime resolution reads the stored values directly; API responses
        // carry the configured names with an empty value, which reads back as
        // "set, hidden" and is preserved on write (see `merge_request_options`).
        let mut request_options =
            crate::services::provider_resolver::provider_request_options(&row.settings);
        for header in &mut request_options.headers {
            header.value.clear();
        }
        let request_options = (!request_options.is_empty()).then_some(request_options);

        Provider {
            api: row
                .settings
                .get("api")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            id: row.id,
            name: row.name.clone(),
            provider_type,
            base_url: row.base_url.clone(),
            api_key_set,
            status: match row.status.as_str() {
                "active" => ProviderStatus::Active,
                _ => ProviderStatus::Disabled,
            },
            managed: row.managed,
            last_synced_at: row.last_synced_at,
            models_reviewed_at: row.models_reviewed_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
            trace,
            request_options,
        }
    }
}

/// Resolve a provider's trace-link configuration by overlaying its stored
/// override (`settings.trace`) onto the driver's default templates. Returns
/// `None` when neither the driver nor the org provides anything to link to, so
/// the UI shows no trace affordance.
fn resolve_trace_config(
    provider_type: &DriverId,
    settings: &serde_json::Value,
) -> Option<ProviderTraceConfig> {
    let (default_generation, default_session) = provider_type.default_trace_templates();

    // A stored override may be partial; missing fields fall back to defaults.
    let stored: Option<ProviderTraceConfig> = settings
        .get("trace")
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let enabled = stored.as_ref().map(|t| t.enabled).unwrap_or(false);
    let generation_url_template = stored
        .as_ref()
        .and_then(|t| t.generation_url_template.clone())
        .or(default_generation);
    let session_url_template = stored
        .as_ref()
        .and_then(|t| t.session_url_template.clone())
        .or(default_session);

    if !enabled && generation_url_template.is_none() && session_url_template.is_none() {
        return None;
    }

    Some(ProviderTraceConfig {
        enabled,
        generation_url_template,
        session_url_template,
    })
}

// THREAT[TM-LLM-032]: bounds and validates connection-level request options so
// a custom header cannot repoint, unframe, or unboundedly grow every outbound
// request to this provider.
/// Reject request options a connection must not carry: too many headers, an
/// empty or syntactically invalid header name, an oversized value, or a
/// connection-level header whose meaning belongs to the transport rather than
/// the caller. Drivers drop the last group anyway; failing here tells the
/// operator instead of silently ignoring what they typed.
/// Fold a submitted set of request options onto the stored one.
///
/// Reads redact header values, so a client that edits a provider round-trips
/// empty values back. Treat a blank value as "leave this header alone" and
/// carry the stored one forward: otherwise saving any unrelated field on the
/// same form silently erases every gateway credential. A header is removed by
/// dropping its name from the list, which is what the UI's blank-row delete
/// already does.
fn merge_request_options(
    stored: &ProviderRequestOptions,
    submitted: &ProviderRequestOptions,
) -> ProviderRequestOptions {
    ProviderRequestOptions {
        headers: submitted
            .headers
            .iter()
            .map(|header| {
                if !header.value.is_empty() {
                    return header.clone();
                }
                let kept = stored
                    .headers
                    .iter()
                    .find(|candidate| candidate.name.eq_ignore_ascii_case(&header.name))
                    .map(|candidate| candidate.value.clone())
                    .unwrap_or_default();
                ProviderRequestHeader {
                    name: header.name.clone(),
                    value: kept,
                }
            })
            .collect(),
        cache_diagnostics: submitted.cache_diagnostics,
    }
}

fn validate_request_options(options: Option<&ProviderRequestOptions>) -> Result<()> {
    let Some(options) = options else {
        return Ok(());
    };
    if options.headers.len() > MAX_PROVIDER_REQUEST_HEADERS {
        return Err(BadRequestError::new(format!(
            "At most {MAX_PROVIDER_REQUEST_HEADERS} custom headers are allowed"
        ))
        .into());
    }
    for header in &options.headers {
        let name = header.name.trim();
        if name.is_empty() {
            return Err(BadRequestError::new("Header name cannot be empty").into());
        }
        if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(BadRequestError::new(format!("Invalid header name: {name}")).into());
        }
        if PROTECTED_PROVIDER_HEADERS
            .iter()
            .any(|protected| name.eq_ignore_ascii_case(protected))
        {
            return Err(BadRequestError::new(format!(
                "Header '{name}' is controlled by the transport and cannot be set"
            ))
            .into());
        }
        if reqwest::header::HeaderValue::from_str(&header.value).is_err() {
            return Err(BadRequestError::new(format!("Invalid value for header '{name}'")).into());
        }
        if header.value.len() > MAX_PROVIDER_REQUEST_HEADER_VALUE_LEN {
            return Err(BadRequestError::new(format!(
                "Value for header '{name}' exceeds {MAX_PROVIDER_REQUEST_HEADER_VALUE_LEN} characters"
            ))
            .into());
        }
    }
    Ok(())
}

/// Bounds on stored custom headers. These are sent on every request to the
/// provider, so a runaway list is a per-call cost, not just a storage one.
const MAX_PROVIDER_REQUEST_HEADERS: usize = 16;
const MAX_PROVIDER_REQUEST_HEADER_VALUE_LEN: usize = 2048;

/// Connection-level headers the transport owns. Mirrors the driver-side list in
/// `everruns_contracts::driver_helpers::merge_request_headers`.
const PROTECTED_PROVIDER_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
];

fn validate_trace_config(trace: Option<&ProviderTraceConfig>) -> Result<()> {
    let Some(trace) = trace else {
        return Ok(());
    };

    validate_trace_template(trace.generation_url_template.as_deref()).map_err(|e| {
        anyhow::Error::from(crate::errors::BadRequestError::new(format!(
            "Invalid generation trace URL template: {e}"
        )))
    })?;
    validate_trace_template(trace.session_url_template.as_deref()).map_err(|e| {
        anyhow::Error::from(crate::errors::BadRequestError::new(format!(
            "Invalid session trace URL template: {e}"
        )))
    })?;

    Ok(())
}

fn validate_trace_template(template: Option<&str>) -> Result<()> {
    let Some(template) = template else {
        return Ok(());
    };
    let rendered = render_trace_template_for_validation(template)?;
    let parsed = validate_safe_url(&rendered)?;
    if parsed.scheme() != "https" {
        return Err(BadRequestError::new("Trace URL templates must use HTTPS").into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| BadRequestError::new("Trace URL templates must include a host"))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.ends_with(".local") || host.ends_with(".internal") {
        return Err(BadRequestError::new("Trace URL template host is not allowed").into());
    }
    Ok(())
}

fn render_trace_template_for_validation(template: &str) -> Result<String> {
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find('{') {
        rendered.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let end = rest.find('}').ok_or_else(|| {
            BadRequestError::new("Trace URL template contains an unclosed placeholder")
        })?;
        let placeholder = &rest[..end];
        match placeholder {
            "response_id" | "session_id" | "turn_id" | "model" => rendered.push_str("placeholder"),
            _ => {
                return Err(BadRequestError::new(format!(
                    "Unsupported trace URL template placeholder: {{{placeholder}}}"
                ))
                .into());
            }
        }
        rest = &rest[end + 1..];
    }

    if rest.contains('}') {
        return Err(
            BadRequestError::new("Trace URL template contains an unopened placeholder").into(),
        );
    }

    rendered.push_str(rest);
    Ok(rendered)
}

pub(crate) fn validate_provider_type(provider_type: &DriverId) -> Result<()> {
    let raw = provider_type.as_str();
    if raw == "openai-codex" {
        return Err(
            BadRequestError::new("Use a personal ChatGPT connection for plan sign-in").into(),
        );
    }
    if raw.trim().is_empty() {
        return Err(BadRequestError::new("Provider type cannot be empty").into());
    }
    // Keep this defense for already-constructed values. HTTP deserialization
    // rejects padding before normalization, so malformed wire ids cannot reach
    // persistence as canonical-but-unintended names.
    if raw != raw.trim() {
        return Err(BadRequestError::new(
            "Provider type cannot have leading or trailing whitespace",
        )
        .into());
    }
    Ok(())
}

pub(crate) fn validate_provider_base_url(
    provider_type: DriverId,
    base_url: Option<&str>,
) -> Result<()> {
    let parsed = match base_url {
        Some(url) => {
            let parsed = validate_safe_url(url)
                .map_err(|e| BadRequestError::new(format!("Invalid base URL: {e}")))?;
            // THREAT[TM-LLM-036]: Provider requests carry credentials, so a
            // public HTTP URL is unsafe even when it passes SSRF validation.
            if parsed.scheme() != "https" {
                return Err(BadRequestError::new(
                    "Invalid base URL: provider base URLs must use HTTPS",
                )
                .into());
            }
            Some(parsed)
        }
        None => None,
    };

    if provider_type == DriverId::AzureOpenAI {
        let parsed = parsed.ok_or_else(|| {
            BadRequestError::new(
                "Invalid base URL: Azure OpenAI providers require a base URL ending in /openai/v1 on an Azure host"
            )
        })?;
        validate_azure_openai_base_url(&parsed)
            .map_err(|e| BadRequestError::new(format!("Invalid base URL: {e}")))?;
    }

    Ok(())
}

fn validate_azure_openai_base_url(url: &Url) -> Result<()> {
    let host = url
        .host_str()
        .ok_or_else(|| {
            anyhow::Error::from(crate::errors::BadRequestError::new(
                "Azure OpenAI base URL must include a host",
            ))
        })?
        .to_ascii_lowercase();

    let valid_host =
        host.ends_with(".openai.azure.com") || host.ends_with(".services.ai.azure.com");
    if !valid_host {
        return Err(anyhow::Error::from(crate::errors::BadRequestError::new(
            "Azure OpenAI base URL must use *.openai.azure.com or *.services.ai.azure.com",
        )));
    }

    let path = url.path().trim_end_matches('/');
    let valid_path = matches!(path, "/openai/v1" | "/openai/v1/responses");
    if !valid_path {
        return Err(anyhow::Error::from(crate::errors::BadRequestError::new(
            "Azure OpenAI base URL must point to /openai/v1 or /openai/v1/responses",
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_PROVIDER_REQUEST_HEADERS, ProviderRequestOptions, merge_request_options,
        resolve_trace_config, validate_provider_base_url, validate_provider_type,
        validate_request_options, validate_trace_config,
    };
    use crate::errors::BadRequestError;
    use crate::kernel_imports::{DriverId, ProviderTraceConfig};
    use everruns_contracts::url_validation::validate_safe_url;

    // ---- Trace config resolution (provider trace links) ----

    #[test]
    fn trace_openrouter_defaults_present_but_disabled_without_override() {
        // OpenRouter ships default templates, but links stay off until an admin
        // opts in, so the resolved config carries the templates with enabled=false.
        let trace =
            resolve_trace_config(&DriverId::OpenRouter, &serde_json::json!({})).expect("some");
        assert!(!trace.enabled);
        assert_eq!(
            trace.generation_url_template.as_deref(),
            Some("https://openrouter.ai/logs?id={response_id}")
        );
        assert_eq!(
            trace.session_url_template.as_deref(),
            Some("https://openrouter.ai/logs")
        );
    }

    #[test]
    fn trace_none_for_driver_without_defaults_or_override() {
        assert!(resolve_trace_config(&DriverId::OpenAI, &serde_json::json!({})).is_none());
    }

    #[test]
    fn trace_override_enables_and_keeps_driver_default_templates() {
        let settings = serde_json::json!({ "trace": { "enabled": true } });
        let trace = resolve_trace_config(&DriverId::OpenRouter, &settings).expect("some");
        assert!(trace.enabled);
        // Missing override fields fall back to the driver defaults.
        assert_eq!(
            trace.generation_url_template.as_deref(),
            Some("https://openrouter.ai/logs?id={response_id}")
        );
    }

    #[test]
    fn trace_override_template_wins_for_any_driver() {
        // A generic provider with no driver default can still configure links.
        let settings = serde_json::json!({
            "trace": {
                "enabled": true,
                "session_url_template": "https://langfuse.example.com/s/{session_id}"
            }
        });
        let trace = resolve_trace_config(&DriverId::OpenAI, &settings).expect("some");
        assert!(trace.enabled);
        assert_eq!(
            trace.session_url_template.as_deref(),
            Some("https://langfuse.example.com/s/{session_id}")
        );
        assert!(trace.generation_url_template.is_none());
    }

    // ---- SSRF prevention tests (EVE-69) ----

    #[test]
    fn trace_template_validation_accepts_https_public_templates() {
        let trace = ProviderTraceConfig {
            enabled: true,
            generation_url_template: Some(
                "https://openrouter.ai/logs?id={response_id}&model={model}".to_string(),
            ),
            session_url_template: Some("https://logs.example.com/s/{session_id}".to_string()),
        };

        assert!(validate_trace_config(Some(&trace)).is_ok());
    }

    #[test]
    fn trace_template_validation_rejects_http() {
        let trace = ProviderTraceConfig {
            enabled: true,
            generation_url_template: Some("http://logs.example.com/{response_id}".to_string()),
            session_url_template: None,
        };

        let err = validate_trace_config(Some(&trace)).unwrap_err();
        assert!(err.to_string().contains("must use HTTPS"));
    }

    #[test]
    fn trace_template_validation_rejects_internal_hosts() {
        for template in [
            "https://127.0.0.1/{response_id}",
            "https://10.0.0.1/{response_id}",
            "https://169.254.169.254/{response_id}",
            "https://router.local/{response_id}",
        ] {
            let trace = ProviderTraceConfig {
                enabled: true,
                generation_url_template: Some(template.to_string()),
                session_url_template: None,
            };
            assert!(
                validate_trace_config(Some(&trace)).is_err(),
                "expected {template} to be rejected"
            );
        }
    }

    // ---- Request options (custom headers, diagnostics) ----

    fn header(name: &str, value: &str) -> everruns_contracts::provider::ProviderRequestHeader {
        everruns_contracts::provider::ProviderRequestHeader {
            name: name.to_string(),
            value: value.to_string(),
        }
    }

    #[test]
    fn blank_submitted_header_values_keep_the_stored_secret() {
        let stored = ProviderRequestOptions {
            headers: vec![
                header("x-gateway-key", "s3cret"),
                header("x-tenant", "acme"),
            ],
            cache_diagnostics: false,
        };
        // What a client sends back after reading redacted values and toggling
        // an unrelated field on the same form.
        let submitted = ProviderRequestOptions {
            headers: vec![header("X-Gateway-Key", ""), header("x-tenant", "")],
            cache_diagnostics: true,
        };

        let merged = merge_request_options(&stored, &submitted);

        assert_eq!(
            merged.header_pairs(),
            vec![
                ("X-Gateway-Key".to_string(), "s3cret".to_string()),
                ("x-tenant".to_string(), "acme".to_string()),
            ]
        );
        assert!(merged.cache_diagnostics);
    }

    #[test]
    fn submitted_header_values_replace_and_dropped_names_are_removed() {
        let stored = ProviderRequestOptions {
            headers: vec![
                header("x-gateway-key", "s3cret"),
                header("x-tenant", "acme"),
            ],
            cache_diagnostics: false,
        };
        let submitted = ProviderRequestOptions {
            headers: vec![header("x-gateway-key", "rotated"), header("x-new", "")],
            cache_diagnostics: false,
        };

        let merged = merge_request_options(&stored, &submitted);

        // A typed value rotates the secret, a name absent from the submission
        // is deleted, and a new name with no value stores nothing to carry.
        assert_eq!(
            merged.header_pairs(),
            vec![
                ("x-gateway-key".to_string(), "rotated".to_string()),
                ("x-new".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn request_options_validation_accepts_ordinary_headers() {
        let options = ProviderRequestOptions {
            headers: vec![header("x-gateway-tenant", "acme")],
            cache_diagnostics: true,
        };
        assert!(validate_request_options(Some(&options)).is_ok());
    }

    #[test]
    fn request_options_validation_rejects_transport_owned_and_malformed_headers() {
        for bad in [
            header("Host", "evil.example"),
            header("bad name", "v"),
            header("", "v"),
        ] {
            let options = ProviderRequestOptions {
                headers: vec![bad.clone()],
                cache_diagnostics: false,
            };
            assert!(
                validate_request_options(Some(&options)).is_err(),
                "expected header {:?} to be rejected",
                bad.name
            );
        }
    }

    #[test]
    fn request_options_validation_rejects_too_many_headers() {
        let options = ProviderRequestOptions {
            headers: (0..MAX_PROVIDER_REQUEST_HEADERS + 1)
                .map(|i| header(&format!("x-h{i}"), "v"))
                .collect(),
            cache_diagnostics: false,
        };
        assert!(validate_request_options(Some(&options)).is_err());
    }

    #[test]
    fn stored_request_options_read_back_and_absent_ones_stay_none() {
        let settings = serde_json::json!({
            "request_options": {
                "headers": [{"name": "x-gateway-tenant", "value": "acme"}],
                "cache_diagnostics": true
            }
        });
        let options = crate::services::provider_resolver::provider_request_options(&settings);
        assert!(options.cache_diagnostics);
        assert_eq!(
            options.header_pairs(),
            vec![("x-gateway-tenant".to_string(), "acme".to_string())]
        );

        // A malformed blob must not take the provider offline.
        let broken = serde_json::json!({ "request_options": "nonsense" });
        assert!(crate::services::provider_resolver::provider_request_options(&broken).is_empty());
    }

    #[test]
    fn provider_type_rejects_empty_external_id() {
        let err = validate_provider_type(&DriverId::external("")).unwrap_err();
        assert!(err.to_string().contains("Provider type cannot be empty"));
        assert!(err.downcast_ref::<BadRequestError>().is_some());
    }

    #[test]
    fn provider_type_rejects_whitespace_external_id() {
        let err = validate_provider_type(&DriverId::external(" \t\n")).unwrap_err();
        assert!(err.to_string().contains("Provider type cannot be empty"));
        assert!(err.downcast_ref::<BadRequestError>().is_some());
    }

    #[test]
    fn provider_type_rejects_padded_external_id() {
        let result = serde_json::from_str::<DriverId>(r#"" openai ""#);
        assert!(result.is_err());
    }

    #[test]
    fn provider_type_accepts_external_id() {
        assert!(validate_provider_type(&DriverId::external("custom-driver")).is_ok());
    }

    #[test]
    fn legacy_codex_cannot_bypass_personal_plan_connections() {
        let err = validate_provider_type(&DriverId::external("openai-codex")).unwrap_err();
        assert!(err.downcast_ref::<BadRequestError>().is_some());
        assert!(err.to_string().contains("personal ChatGPT connection"));
    }

    #[test]
    fn create_rejects_localhost_base_url() {
        let url = "https://127.0.0.1/v1";
        let err = validate_safe_url(url).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Blocked host"),
            "expected blocked host error, got: {msg}"
        );
    }

    #[test]
    fn create_rejects_private_ip_base_url() {
        let url = "https://10.0.0.1/v1";
        let err = validate_safe_url(url).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Blocked host"),
            "expected blocked host error, got: {msg}"
        );
    }

    #[test]
    fn create_rejects_metadata_endpoint_base_url() {
        let url = "https://169.254.169.254/latest/meta-data/";
        let err = validate_safe_url(url).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Blocked host"),
            "expected blocked host error, got: {msg}"
        );
    }

    #[test]
    fn create_accepts_valid_public_base_url() {
        assert!(validate_safe_url("https://api.openai.com/v1").is_ok());
        assert!(validate_safe_url("https://api.anthropic.com/v1").is_ok());
        assert!(validate_safe_url("https://resource.openai.azure.com/openai/v1").is_ok());
    }

    #[test]
    fn provider_base_url_rejects_public_http() {
        let err = validate_provider_base_url(DriverId::OpenAI, Some("http://api.openai.com/v1"))
            .unwrap_err();
        assert!(err.to_string().contains("must use HTTPS"));
    }

    #[test]
    fn azure_openai_requires_base_url() {
        let err = validate_provider_base_url(DriverId::AzureOpenAI, None).unwrap_err();
        assert!(
            err.to_string()
                .contains("Invalid base URL: Azure OpenAI providers require a base URL")
        );
    }

    #[test]
    fn azure_openai_rejects_non_azure_hosts() {
        let err =
            validate_provider_base_url(DriverId::AzureOpenAI, Some("https://api.openai.com/v1"))
                .unwrap_err();
        assert!(err.to_string().contains("*.openai.azure.com"));
    }

    #[test]
    fn azure_openai_accepts_supported_domains() {
        assert!(
            validate_provider_base_url(
                DriverId::AzureOpenAI,
                Some("https://resource.openai.azure.com/openai/v1"),
            )
            .is_ok()
        );
        assert!(
            validate_provider_base_url(
                DriverId::AzureOpenAI,
                Some("https://resource.services.ai.azure.com/openai/v1/responses"),
            )
            .is_ok()
        );
    }

    #[test]
    fn azure_openai_rejects_chat_completions_base_url() {
        let err = validate_provider_base_url(
            DriverId::AzureOpenAI,
            Some("https://resource.openai.azure.com/openai/v1/chat/completions"),
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("/openai/v1 or /openai/v1/responses")
        );
    }

    // ---- Host-managed provider enforcement (EVE-810) ----

    mod managed {
        use crate::domains::providers::ProviderService;
        use crate::domains::providers::types::UpdateProviderRequest;
        use crate::kernel_imports::{Caller, OrgRole, PolicyError};
        use crate::storage::CreateProviderRow;
        use crate::storage::StorageBackend;
        use std::sync::Arc;
        use uuid::Uuid;

        fn caller(org_id: i64) -> Caller {
            Caller {
                org_id,
                org_public_id: format!("org_{org_id:032}"),
                user_id: None,
                role: OrgRole::Owner,
                is_platform_user: false,
                is_internal: false,
                read_only: false,
            }
        }

        fn name_update(name: &str) -> UpdateProviderRequest {
            UpdateProviderRequest {
                api: None,
                name: Some(name.to_string()),
                provider_type: None,
                base_url: None,
                api_key: None,
                credentials: None,
                status: None,
                trace: None,
                request_options: None,
            }
        }

        async fn seed_provider(db: &StorageBackend, org_id: i64, managed: bool) -> Uuid {
            let row = db
                .create_provider(
                    org_id,
                    CreateProviderRow {
                        name: "Gateway".to_string(),
                        provider_type: "openai".to_string(),
                        base_url: None,
                        api_key_encrypted: None,
                        settings: None,
                    },
                )
                .await
                .unwrap();
            let id = row.id.uuid();
            if managed {
                assert!(db.set_provider_managed(org_id, id, true).await.unwrap());
            }
            id
        }

        #[tokio::test]
        async fn update_of_managed_provider_is_forbidden() {
            let db = Arc::new(StorageBackend::test_database());
            let org_id = 1;
            let id = seed_provider(&db, org_id, true).await;
            let service = ProviderService::new(db.clone(), None);

            let err = service
                .update(&caller(org_id), id, name_update("renamed"))
                .await
                .unwrap_err();
            assert!(
                err.downcast_ref::<PolicyError>().is_some(),
                "expected PolicyError (403), got: {err}"
            );
            // GET still works and exposes the managed flag.
            let got = service.get(&caller(org_id), id).await.unwrap().unwrap();
            assert!(got.managed);
            // The name was not changed.
            assert_eq!(got.name, "Gateway");
        }

        #[tokio::test]
        async fn delete_of_managed_provider_is_forbidden() {
            let db = Arc::new(StorageBackend::test_database());
            let org_id = 1;
            let id = seed_provider(&db, org_id, true).await;
            let service = ProviderService::new(db.clone(), None);

            let err = service.delete(&caller(org_id), id).await.unwrap_err();
            assert!(
                err.downcast_ref::<PolicyError>().is_some(),
                "expected PolicyError (403), got: {err}"
            );
            // Row survives the rejected delete.
            assert!(db.get_provider(org_id, id).await.unwrap().is_some());
        }

        #[tokio::test]
        async fn unmanaged_provider_stays_editable_and_deletable() {
            let db = Arc::new(StorageBackend::test_database());
            let org_id = 1;
            let id = seed_provider(&db, org_id, false).await;
            let service = ProviderService::new(db.clone(), None);

            let updated = service
                .update(&caller(org_id), id, name_update("renamed"))
                .await
                .unwrap()
                .expect("provider exists");
            assert_eq!(updated.name, "renamed");
            assert!(!updated.managed);

            assert!(service.delete(&caller(org_id), id).await.unwrap());
            assert!(db.get_provider(org_id, id).await.unwrap().is_none());
        }
    }

    // ---- Unique names and model review (Models / Providers page) ----

    mod naming_and_review {
        use crate::domains::models::ModelService;
        use crate::domains::providers::ProviderService;
        use crate::domains::providers::types::{CreateProviderRequest, UpdateProviderRequest};
        use crate::errors::ConflictError;
        use crate::kernel_imports::{Caller, OrgRole, contracts::provider::DriverId};
        use crate::storage::{CreateModelRow, StorageBackend};
        use std::sync::Arc;

        fn caller(org_id: i64) -> Caller {
            Caller {
                org_id,
                org_public_id: format!("org_{org_id:032}"),
                user_id: None,
                role: OrgRole::Owner,
                is_platform_user: false,
                is_internal: false,
                read_only: false,
            }
        }

        fn create(name: &str) -> CreateProviderRequest {
            CreateProviderRequest {
                api: None,
                name: name.to_string(),
                provider_type: DriverId::OpenAI,
                base_url: None,
                api_key: None,
                credentials: None,
                trace: None,
                request_options: None,
            }
        }

        fn rename(name: &str) -> UpdateProviderRequest {
            UpdateProviderRequest {
                api: None,
                name: Some(name.to_string()),
                provider_type: None,
                base_url: None,
                api_key: None,
                credentials: None,
                status: None,
                trace: None,
                request_options: None,
            }
        }

        #[tokio::test]
        async fn provider_names_are_unique_ignoring_case() {
            let db = Arc::new(StorageBackend::test_database());
            let service = ProviderService::new(db.clone(), None);
            let owner = caller(1);

            let first = service.create(&owner, create("Azure prod")).await.unwrap();
            let err = service
                .create(&owner, create("  azure PROD "))
                .await
                .unwrap_err();
            assert!(
                err.downcast_ref::<ConflictError>().is_some(),
                "expected ConflictError (409), got: {err}"
            );

            // A second instance of the same driver is fine under its own name.
            let second = service.create(&owner, create("Azure dev")).await.unwrap();
            let err = service
                .update(&owner, second.id.uuid(), rename("Azure Prod"))
                .await
                .unwrap_err();
            assert!(err.downcast_ref::<ConflictError>().is_some());

            // Renaming a provider to its own name (another casing) is not a clash.
            let renamed = service
                .update(&owner, first.id.uuid(), rename("AZURE PROD"))
                .await
                .unwrap()
                .expect("provider exists");
            assert_eq!(renamed.name, "AZURE PROD");

            // Another org may use the same name.
            service
                .create(&caller(2), create("Azure prod"))
                .await
                .unwrap();
        }

        async fn discovered(
            db: &StorageBackend,
            org_id: i64,
            provider: &crate::domains::providers::record::Provider,
            model_id: &str,
            enabled: bool,
        ) {
            db.create_model(
                org_id,
                CreateModelRow {
                    provider_id: provider.id,
                    model_id: model_id.to_string(),
                    display_name: model_id.to_string(),
                    capabilities: vec!["chat".to_string()],
                    is_favorite: false,
                    enabled,
                    source: "discovered".to_string(),
                    provider_metadata: None,
                },
            )
            .await
            .unwrap();
        }

        async fn new_model_ids(models: &ModelService, owner: &Caller) -> Vec<String> {
            let mut ids: Vec<String> = models
                .list_all_with_filters(owner, None, true, false)
                .await
                .unwrap()
                .into_iter()
                .filter(|model| model.is_new)
                .map(|model| model.model_id)
                .collect();
            ids.sort();
            ids
        }

        #[tokio::test]
        async fn discovered_models_are_new_until_reviewed() {
            let db = Arc::new(StorageBackend::test_database());
            let providers = ProviderService::new(db.clone(), None);
            let models = ModelService::new(db.clone());
            let owner = caller(1);

            let provider = providers.create(&owner, create("OpenAI")).await.unwrap();
            assert!(provider.models_reviewed_at.is_none());
            discovered(&db, 1, &provider, "gpt-a", false).await;
            discovered(&db, 1, &provider, "gpt-enabled", true).await;

            // Never reviewed: every still-disabled discovery is new; an
            // enabled one has already been chosen.
            assert_eq!(new_model_ids(&models, &owner).await, vec!["gpt-a"]);

            let reviewed = providers
                .mark_models_reviewed(&owner, provider.id.uuid())
                .await
                .unwrap();
            assert!(reviewed);
            assert!(new_model_ids(&models, &owner).await.is_empty());
            let provider = providers
                .get(&owner, provider.id.uuid())
                .await
                .unwrap()
                .unwrap();
            assert!(provider.models_reviewed_at.is_some());

            // A later discovery is new again.
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            discovered(&db, 1, &provider, "gpt-b", false).await;
            assert_eq!(new_model_ids(&models, &owner).await, vec!["gpt-b"]);

            // Another org cannot mark this provider reviewed.
            assert!(
                !providers
                    .mark_models_reviewed(&caller(2), provider.id.uuid())
                    .await
                    .unwrap()
            );
        }

        #[tokio::test]
        async fn models_the_provider_stopped_listing_are_marked_stale() {
            let db = Arc::new(StorageBackend::test_database());
            let providers = ProviderService::new(db.clone(), None);
            let models = ModelService::new(db.clone());
            let owner = caller(1);

            let provider = providers.create(&owner, create("OpenAI")).await.unwrap();
            discovered(&db, 1, &provider, "gpt-gone", true).await;
            // A sync after the model was last seen, which did not list it.
            db.update_provider_last_synced(
                1,
                provider.id.uuid(),
                chrono::Utc::now() + chrono::Duration::seconds(1),
            )
            .await
            .unwrap();

            let listed = models
                .list_all_with_filters(&owner, None, true, false)
                .await
                .unwrap();
            let gone = listed
                .iter()
                .find(|model| model.model_id == "gpt-gone")
                .expect("stale models stay listed when include_stale is set");
            assert!(gone.stale);
            assert!(!gone.is_new);

            let hidden = models
                .list_all_with_filters(&owner, None, false, false)
                .await
                .unwrap();
            assert!(hidden.iter().all(|model| model.model_id != "gpt-gone"));
        }
    }
}
