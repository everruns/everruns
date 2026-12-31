// Model Sync Service
//
// Handles synchronization of models from provider APIs into the database.
// Supports both manual sync (via API endpoint) and background sync (periodic).
//
// Decision: Reuses the same API key resolution logic as ProviderResolverService
// (decrypt the saved account; tenant sync never reads deployment keys). Enumerates providers across
// all orgs for background sync, not just DEFAULT_ORG_ID.

use crate::kernel_imports::{
    contracts::driver_registry::DiscoveredModel, contracts::driver_registry::DriverRegistry,
    contracts::driver_registry::ProviderConfig, contracts::model_profiles::get_model_profile,
    contracts::provider::DriverId, contracts::typed_id::ProviderId,
};
use crate::services::provider_resolver::resolve_provider_api_key;
use crate::storage::{CreateModelRow, EncryptionService, ProviderRow, StorageBackend, UpdateModel};
use anyhow::{Context, Result};
use chrono::Utc;
use everruns_contracts::error_causes::WithCauses as _;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

/// Result of a model sync operation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SyncResult {
    /// Sync succeeded
    Success {
        /// Number of new models discovered
        created: usize,
        /// Number of existing models updated
        updated: usize,
        /// Number of models marked as stale (no longer in API)
        stale: usize,
    },
    /// Provider doesn't support model listing (e.g., custom URL)
    NotSupported,
    /// Sync failed with error
    Failed { error: String },
}

pub struct ModelSyncService {
    db: Arc<StorageBackend>,
    driver_registry: Arc<DriverRegistry>,
    encryption: Option<Arc<EncryptionService>>,
}

impl ModelSyncService {
    pub fn new(
        db: Arc<StorageBackend>,
        driver_registry: Arc<DriverRegistry>,
        encryption: Option<Arc<EncryptionService>>,
    ) -> Self {
        Self {
            db,
            driver_registry,
            encryption,
        }
    }

    /// Sync models for a single provider
    pub async fn sync_provider(&self, org_id: i64, provider_id: Uuid) -> Result<SyncResult> {
        // Get the provider
        let provider_row = self
            .db
            .get_provider(org_id, provider_id)
            .await?
            .context("Provider not found")?;

        // Parse provider type
        let provider_type: DriverId = provider_row
            .provider_type
            .parse()
            .map_err(|e| anyhow::anyhow!("Invalid provider type: {}", e))?;

        // Get API key from DB (fail closed — no env fallback in tenant path).
        let api_key = if provider_row.provider_type == "chatgpt" {
            Some(
                crate::domains::user_connections::chatgpt::access_token(
                    self.db.clone(),
                    self.encryption.clone(),
                    &provider_row,
                )
                .await?,
            )
        } else {
            self.resolve_api_key(&provider_row)?
        };
        let Some(api_key) = api_key else {
            return Ok(SyncResult::Failed {
                error: "No API key configured for provider".to_string(),
            });
        };

        // Create driver for the provider; the open conversion handles built-in
        // and External providers uniformly.
        let driver_type: DriverId = provider_type;
        // LlmSim is a test-only provider with no models to sync.
        if driver_type == DriverId::LlmSim {
            return Ok(SyncResult::NotSupported);
        }

        let mut config = ProviderConfig::for_provider(
            everruns_contracts::runtime_provider::ProviderKey::new(provider_id.to_string()),
            driver_type,
        );
        config.api_key = Some(api_key);
        config.base_url = provider_row.base_url.clone();
        config.api = crate::services::provider_resolver::provider_api(&provider_row.settings)?;
        config.request_options =
            crate::services::provider_resolver::provider_request_options(&provider_row.settings);

        let provider = self
            .driver_registry
            .create_provider(&config)
            .map_err(|e| anyhow::anyhow!("Failed to compose provider: {e}"))?;
        let existing = self
            .db
            .list_models_for_provider(org_id, provider_id)
            .await?;
        seed_registry_models(&self.db, &provider_row, |id, key| {
            existing.iter().any(|model| {
                model.model_id == id
                    || crate::domains::models::catalog::key(model.provider_metadata.as_ref()) == key
            })
        })
        .await?;
        let driver = provider;
        // Call list_models on the driver
        let discovered = match driver.list_models().await {
            Ok(Some(models)) => models,
            Ok(None) => {
                tracing::debug!(
                    provider_id = %provider_id,
                    "Provider driver doesn't support model listing"
                );
                return Ok(SyncResult::NotSupported);
            }
            Err(e) => {
                // Provider-side failure (bad key, outage), surfaced to the caller.
                tracing::warn!(
                    provider_id = %provider_id,
                    error = %e.with_causes(),
                    "Failed to list models from provider"
                );
                return Ok(SyncResult::Failed {
                    error: format!("Failed to list models: {}", e),
                });
            }
        };

        tracing::info!(
            provider_id = %provider_id,
            count = discovered.len(),
            "Discovered models from provider API"
        );

        self.record_sync(&provider_row, &discovered).await
    }

    /// Store a provider's model listing and stamp the provider as synced.
    ///
    /// Decision: one timestamp is written to every seen model's `last_seen_at`
    /// and to the provider's `last_synced_at`. Staleness is read back as
    /// `last_seen_at < last_synced_at`, so stamping the provider with a later
    /// clock reading than the models (and leaving new models' `last_seen_at`
    /// NULL) marked every listed model "No longer listed" after each sync.
    async fn record_sync(
        &self,
        provider_row: &ProviderRow,
        discovered: &[DiscoveredModel],
    ) -> Result<SyncResult> {
        let now = Utc::now();
        let sync_result = self
            .sync_models_to_db(provider_row, discovered, now)
            .await?;
        self.db
            .update_provider_last_synced(provider_row.org_id, provider_row.id.uuid(), now)
            .await?;
        // A sync decides which models are still listed.
        crate::domains::health_issues::model_health::check_org(&self.db, provider_row.org_id).await;
        Ok(sync_result)
    }

    /// Sync all providers across all orgs.
    pub async fn sync_all(&self) -> Result<Vec<(ProviderId, SyncResult)>> {
        self.sync_providers(None).await
    }

    /// Sync providers not synced within `max_age` (called by the background
    /// job). The age comes from `last_synced_at`, so the schedule survives
    /// restarts: an in-process timer alone never fired on servers redeployed
    /// more often than the interval.
    pub async fn sync_due(
        &self,
        max_age: chrono::Duration,
    ) -> Result<Vec<(ProviderId, SyncResult)>> {
        self.sync_providers(Some(max_age)).await
    }

    async fn sync_providers(
        &self,
        max_age: Option<chrono::Duration>,
    ) -> Result<Vec<(ProviderId, SyncResult)>> {
        let due_before = max_age.map(|age| Utc::now() - age);
        let orgs = self.db.list_organizations().await?;
        let mut results = Vec::new();

        for org in &orgs {
            let providers = self.db.list_providers(org.org_id).await?;
            for provider in providers {
                // Seeded catalog providers exist in every org before a key is
                // configured. Without a key there is nothing to sync, so skip
                // quietly instead of reporting a failure each interval.
                if !provider.api_key_set {
                    tracing::debug!(
                        provider_id = %provider.id,
                        org_id = provider.org_id,
                        "Skipping model sync: no API key configured for provider"
                    );
                    continue;
                }
                if let Some(due_before) = due_before
                    && provider
                        .last_synced_at
                        .is_some_and(|synced| synced > due_before)
                {
                    continue;
                }
                let result = self
                    .sync_provider(provider.org_id, provider.id.uuid())
                    .await
                    .unwrap_or_else(|e| SyncResult::Failed {
                        error: e.to_string(),
                    });
                results.push((provider.id, result));
            }
        }

        Ok(results)
    }

    /// Sync discovered models to database
    async fn sync_models_to_db(
        &self,
        provider: &ProviderRow,
        discovered: &[DiscoveredModel],
        now: chrono::DateTime<Utc>,
    ) -> Result<SyncResult> {
        let mut created = 0;
        let mut updated = 0;

        // Parse provider type for profile lookup
        let provider_type: DriverId = provider
            .provider_type
            .parse()
            .unwrap_or_else(|_| unreachable!());

        // Get existing models for this provider
        let existing = self
            .db
            .list_models_for_provider(provider.org_id, provider.id.uuid())
            .await?;
        let existing_ids: std::collections::HashSet<_> =
            existing.iter().map(|m| m.model_id.as_str()).collect();

        // Track which model_ids we've seen in this sync
        let mut seen_model_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        // Rows this sync already stamped as seen.
        let mut stamped: std::collections::HashSet<Uuid> = std::collections::HashSet::new();

        for (rank, model) in discovered.iter().enumerate() {
            seen_model_ids.insert(model.model_id.clone());

            // Build provider metadata (includes discovered_profile when available)
            let mut metadata = serde_json::json!({
                "display_name": model.display_name,
                "created_at": model.created_at,
                "owned_by": model.owned_by,
                "discovered_profile": model.discovered_profile,
                "catalog_order": (provider.provider_type == "chatgpt").then_some(rank),
            });

            let stored = existing
                .iter()
                .find(|m| m.model_id == model.model_id)
                .and_then(|m| m.provider_metadata.as_ref());
            // Keep a stored binding, except a custom one the registry has
            // since learned: a row saved as `custom/openrouter/openai/gpt-6.1-sol`
            // before the registry knew OpenRouter's spelling takes the real
            // identity (and its prices) now, when the service agrees.
            let learned = everruns_contracts::model_profile_data::get_model_profile_key(
                &provider.provider_type,
                &model.model_id,
            )
            .filter(|key| {
                let stored_key = crate::domains::models::catalog::key(stored);
                stored_key.starts_with("custom/")
                    && everruns_contracts::model_profile_data::all_profile_entries()
                        .iter()
                        .find(|entry| &entry.key == key)
                        .is_some_and(|entry| {
                            entry.service == crate::domains::models::catalog::service(stored)
                        })
            });
            if let Some(binding) = stored
                .and_then(|m| m.get(crate::domains::models::catalog::BINDING))
                .filter(|_| learned.is_none())
            {
                metadata[crate::domains::models::catalog::BINDING] = binding.clone();
            }
            if metadata
                .get(crate::domains::models::catalog::BINDING)
                .is_none()
            {
                metadata = crate::domains::models::catalog::assign(
                    &provider.provider_type,
                    &model.model_id,
                    &model.capabilities,
                    None,
                    None,
                    Some(metadata),
                )?;
            }
            // A catalog can list a registry model under another spelling than
            // the predefined row already carries (OpenRouter's
            // `~typesafe/jev-latest` for `jev-latest`). One row per model.
            let key = crate::domains::models::catalog::key(Some(&metadata));
            if !key.starts_with("custom/")
                && existing.iter().any(|row| {
                    row.source == "predefined"
                        && row.model_id != model.model_id
                        && crate::domains::models::catalog::key(row.provider_metadata.as_ref())
                            == key
                })
            {
                continue;
            }
            let mut capabilities = model.capabilities.clone();
            let tag = crate::domains::models::catalog::service(Some(&metadata)).to_string();
            if !capabilities.contains(&tag) {
                capabilities.push(tag);
            }

            if existing_ids.contains(model.model_id.as_str()) {
                // Update existing model's last_seen_at and metadata
                if let Some(existing_model) = existing.iter().find(|m| m.model_id == model.model_id)
                {
                    let update = UpdateModel {
                        last_seen_at: Some(now),
                        provider_metadata: Some(metadata),
                        capabilities: Some(capabilities.clone()),
                        ..Default::default()
                    };
                    self.db
                        .update_model(provider.org_id, existing_model.id.uuid(), update)
                        .await?;
                    stamped.insert(existing_model.id.uuid());
                    updated += 1;
                }
            } else {
                // Create new model in the same org as the provider
                // Try to get display name from model profile first, then API response, then model_id
                let display_name = get_model_profile(&provider_type, &model.model_id)
                    .map(|p| p.name)
                    .or_else(|| model.display_name.clone())
                    .unwrap_or_else(|| model.model_id.clone());

                let input = CreateModelRow {
                    provider_id: provider.id,
                    model_id: model.model_id.clone(),
                    display_name,
                    capabilities: capabilities.clone(),
                    enabled: provider.provider_type == "chatgpt",
                    is_favorite: false,
                    source: "discovered".to_string(),
                    provider_metadata: Some(metadata),
                };

                let row = self.db.create_model(provider.org_id, input).await?;
                // The insert leaves `last_seen_at` NULL, which reads as stale.
                self.db
                    .update_model(
                        provider.org_id,
                        row.id.uuid(),
                        UpdateModel {
                            last_seen_at: Some(now),
                            ..Default::default()
                        },
                    )
                    .await?;
                created += 1;
            }
        }

        // A stored row the loop did not stamp can still be listed: the
        // provider may list the same model under its own spelling. A row
        // moved from the OpenAI provider to OpenRouter keeps `gpt-6.1-sol`
        // while OpenRouter lists `openai/gpt-6.1-sol`, and a row the catalog
        // dedupe above skipped is listed by its exact id.
        // Decision: compare normalized identities (`catalog::identity`), so
        // "no longer listed" means no spelling of the model was listed. Rows
        // matching nothing keep their older `last_seen_at`, which is how
        // staleness (`last_seen_at < last_synced_at`) is read back.
        let listed_identities: std::collections::HashSet<String> = discovered
            .iter()
            .filter_map(|model| {
                crate::domains::models::catalog::identity(&provider.provider_type, &model.model_id)
            })
            .collect();
        let mut stale = 0;
        for row in existing
            .iter()
            .filter(|row| row.source == "discovered" && !stamped.contains(&row.id.uuid()))
        {
            if listed_under_any_spelling(
                &provider.provider_type,
                row,
                &seen_model_ids,
                &listed_identities,
            ) {
                self.db
                    .update_model(
                        provider.org_id,
                        row.id.uuid(),
                        UpdateModel {
                            last_seen_at: Some(now),
                            ..Default::default()
                        },
                    )
                    .await?;
            } else {
                stale += 1;
            }
        }

        Ok(SyncResult::Success {
            created,
            updated,
            stale,
        })
    }

    /// Resolve API key for a provider (delegates to shared helper).
    fn resolve_api_key(&self, provider_row: &ProviderRow) -> Result<Option<String>> {
        resolve_provider_api_key(&self.db, self.encryption.as_deref(), provider_row)
    }
}

/// Whether a stored row names a model the provider just listed: by its exact
/// id, or by its normalized identity (`catalog::row_identity`).
fn listed_under_any_spelling(
    driver: &str,
    row: &crate::storage::ModelRow,
    listed_ids: &std::collections::HashSet<String>,
    listed_identities: &std::collections::HashSet<String>,
) -> bool {
    listed_ids.contains(&row.model_id)
        || crate::domains::models::catalog::row_identity(
            driver,
            &row.model_id,
            row.provider_metadata.as_ref(),
        )
        .is_some_and(|identity| listed_identities.contains(&identity))
}

/// Offline catalog entries for drivers without live discovery. This includes
/// pinned decision models and Bedrock's curated Ergo profile.
pub(crate) fn registry_models_without_discovery(
    provider_type: &str,
) -> Vec<everruns_contracts::model_profile_data::ModelProfileEntry> {
    everruns_contracts::model_profile_data::profile_entries_for_provider(provider_type)
        .into_iter()
        .filter(|entry| {
            entry.service == everruns_contracts::ServiceKind::Decisions
                || provider_type == "bedrock"
        })
        .map(|mut entry| {
            if provider_type == "openrouter" {
                entry.model_id =
                    everruns_contracts::model_profile_data::openrouter_decision_model_id(
                        &entry.model_id,
                    )
                    .to_owned();
            } else if provider_type == "bedrock" {
                entry.model_id = everruns_contracts::model_profile_data::provider_model_id(
                    provider_type,
                    &entry.key,
                )
                .unwrap_or(&entry.model_id)
                .to_owned();
            }
            entry
        })
        .collect()
}

/// Add the registry's offline models a provider lacks, disabled, as
/// `predefined` rows. Returns how many were added. `exists(model_id,
/// profile_key)` matches by profile too, so a row saved under an older
/// spelling (`jev-latest` before OpenRouter's `~typesafe/jev-latest`) counts.
///
/// Runs on every sync and whenever the Models page loads, so a model added to
/// the registry by a release shows up without waiting for the next sync.
/// Concurrent loads can race on the `(provider_id, model_id)` unique index;
/// the loser's insert fails and is skipped, since the row now exists.
pub(crate) async fn seed_registry_models(
    db: &StorageBackend,
    provider_row: &ProviderRow,
    exists: impl Fn(&str, &str) -> bool,
) -> Result<usize> {
    let mut added = 0;
    for entry in registry_models_without_discovery(&provider_row.provider_type) {
        if exists(&entry.model_id, &entry.key) {
            continue;
        }
        let model_id = entry.model_id.clone();
        let created = db
            .create_model(
                provider_row.org_id,
                CreateModelRow {
                    provider_id: provider_row.id,
                    model_id: entry.model_id,
                    display_name: entry.profile.name,
                    capabilities: vec![entry.service.to_string()],
                    enabled: false,
                    is_favorite: false,
                    source: "predefined".into(),
                    provider_metadata: None,
                },
            )
            .await;
        match created {
            Ok(_) => added += 1,
            Err(error) => tracing::debug!(
                provider_id = %provider_row.id,
                model_id,
                error = %error.with_causes(),
                "Registry model not added (likely added concurrently)"
            ),
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{CreateOrganizationRow, CreateProviderRow};

    #[test]
    fn bedrock_offline_catalog_uses_callable_ergo_profile() {
        let entries = registry_models_without_discovery("bedrock");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].model_id, "global.amazon.ergo-1.0");
        assert_eq!(entries[0].key, "amazon/ergo-1.0");
        assert_eq!(entries[0].service, everruns_contracts::ServiceKind::Chat);
    }

    #[test]
    fn test_sync_result_success_serialization() {
        let result = SyncResult::Success {
            created: 5,
            updated: 10,
            stale: 2,
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains(r#""status":"success""#));
        assert!(json.contains(r#""created":5"#));
        assert!(json.contains(r#""updated":10"#));
        assert!(json.contains(r#""stale":2"#));

        let deserialized: SyncResult = serde_json::from_str(&json).unwrap();
        match deserialized {
            SyncResult::Success {
                created,
                updated,
                stale,
            } => {
                assert_eq!(created, 5);
                assert_eq!(updated, 10);
                assert_eq!(stale, 2);
            }
            _ => panic!("Expected Success variant"),
        }
    }

    #[test]
    fn test_sync_result_not_supported_serialization() {
        let result = SyncResult::NotSupported;

        let json = serde_json::to_string(&result).unwrap();
        assert_eq!(json, r#"{"status":"not_supported"}"#);

        let deserialized: SyncResult = serde_json::from_str(&json).unwrap();
        assert!(matches!(deserialized, SyncResult::NotSupported));
    }

    #[test]
    fn test_sync_result_failed_serialization() {
        let result = SyncResult::Failed {
            error: "API error".to_string(),
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains(r#""status":"failed""#));
        assert!(json.contains(r#""error":"API error""#));

        let deserialized: SyncResult = serde_json::from_str(&json).unwrap();
        match deserialized {
            SyncResult::Failed { error } => {
                assert_eq!(error, "API error");
            }
            _ => panic!("Expected Failed variant"),
        }
    }

    #[tokio::test]
    async fn models_the_provider_still_lists_are_not_stale_after_a_sync() {
        use crate::domains::models::ModelService;
        use crate::kernel_imports::{Caller, OrgRole};
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let service = ModelSyncService::new(db.clone(), Arc::new(DriverRegistry::new()), None);
        let models = ModelService::new(db.clone());
        let caller = Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: format!("org_{DEFAULT_ORG_ID:032}"),
            user_id: None,
            role: OrgRole::Owner,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        };
        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI sync".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();
        let listed = |id: &str| DiscoveredModel {
            model_id: id.to_string(),
            display_name: None,
            created_at: None,
            owned_by: None,
            capabilities: vec!["chat".to_string()],
            discovered_profile: None,
        };
        let stale = |models: &[crate::domains::models::record::ModelWithProvider], id: &str| {
            models
                .iter()
                .find(|model| model.model_id == id)
                .unwrap_or_else(|| panic!("{id} is listed"))
                .stale
        };

        service
            .record_sync(&provider, &[listed("gpt-kept"), listed("gpt-gone")])
            .await
            .unwrap();
        let after_first = models
            .list_all_with_filters(&caller, None, true, false)
            .await
            .unwrap();
        assert!(!stale(&after_first, "gpt-kept"));
        assert!(!stale(&after_first, "gpt-gone"));

        // The next sync no longer lists `gpt-gone`; only that one is stale.
        service
            .record_sync(&provider, &[listed("gpt-kept")])
            .await
            .unwrap();
        let after_second = models
            .list_all_with_filters(&caller, None, true, false)
            .await
            .unwrap();
        assert!(!stale(&after_second, "gpt-kept"));
        assert!(stale(&after_second, "gpt-gone"));
    }

    /// A row moved onto OpenRouter from the OpenAI provider keeps OpenAI's
    /// spelling (`gpt-6.1-sol`) while OpenRouter lists `openai/gpt-6.1-sol`.
    /// It is the same model, so the sync counts it as listed; a model the
    /// provider lists under no spelling still reads as no longer listed.
    #[tokio::test]
    async fn a_model_listed_under_the_providers_own_spelling_is_not_stale() {
        use crate::domains::models::ModelService;
        use crate::kernel_imports::{Caller, OrgRole};
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let service = ModelSyncService::new(db.clone(), Arc::new(DriverRegistry::new()), None);
        let models = ModelService::new(db.clone());
        let caller = Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: format!("org_{DEFAULT_ORG_ID:032}"),
            user_id: None,
            role: OrgRole::Owner,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        };
        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenRouter sync".to_string(),
                    provider_type: "openrouter".to_string(),
                    base_url: None,
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();
        // Rows saved under OpenAI's spelling, as a move between providers
        // leaves them.
        for model_id in ["gpt-6.1-sol", "gpt-6-sol"] {
            let metadata = crate::domains::models::catalog::assign(
                "openai",
                model_id,
                &["chat".to_string()],
                None,
                None,
                None,
            )
            .unwrap();
            db.create_model(
                DEFAULT_ORG_ID,
                CreateModelRow {
                    provider_id: provider.id,
                    model_id: model_id.to_string(),
                    display_name: model_id.to_string(),
                    capabilities: vec!["chat".to_string()],
                    enabled: true,
                    is_favorite: false,
                    source: "discovered".to_string(),
                    provider_metadata: Some(metadata),
                },
            )
            .await
            .unwrap();
        }
        let listed = DiscoveredModel {
            model_id: "openai/gpt-6.1-sol".to_string(),
            display_name: None,
            created_at: None,
            owned_by: None,
            capabilities: vec!["chat".to_string()],
            discovered_profile: None,
        };

        let result = service.record_sync(&provider, &[listed]).await.unwrap();
        assert!(
            matches!(result, SyncResult::Success { stale: 1, .. }),
            "{result:?}"
        );
        let after = models
            .list_all_with_filters(&caller, None, true, false)
            .await
            .unwrap();
        let stale = |id: &str| {
            after
                .iter()
                .find(|model| model.model_id == id && model.provider_id == provider.id)
                .unwrap_or_else(|| panic!("{id} is stored"))
                .stale
        };
        assert!(!stale("gpt-6.1-sol"), "listed as openai/gpt-6.1-sol");
        assert!(!stale("openai/gpt-6.1-sol"));
        // OpenRouter lists no spelling of GPT-6 Sol in this sync.
        assert!(stale("gpt-6-sol"));
    }

    // --- resolve_api_key tests ---

    #[tokio::test]
    async fn test_resolve_api_key_with_encrypted_key() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let encryption = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, Some(encryption.clone()));

        // Create provider with encrypted API key (DEFAULT_ORG pre-exists)
        let encrypted_key = encryption.encrypt_string("sk-secret-from-db").unwrap();

        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(encrypted_key),
                    settings: None,
                },
            )
            .await
            .unwrap();

        // resolve_api_key should decrypt the DB key
        let resolved = service.resolve_api_key(&provider).unwrap();
        assert_eq!(resolved, Some("sk-secret-from-db".to_string()));
    }

    #[tokio::test]
    async fn test_resolve_api_key_no_encryption_service_returns_none() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, None);

        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(vec![1, 2, 3]), // encrypted but no service
                    settings: None,
                },
            )
            .await
            .unwrap();

        // Encrypted key but no decryption service -> None (fail closed)
        let resolved = service.resolve_api_key(&provider).unwrap();
        assert!(resolved.is_none());
    }

    #[tokio::test]
    async fn test_resolve_api_key_no_db_key_returns_none() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, None);

        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "Anthropic".to_string(),
                    provider_type: "anthropic".to_string(),
                    base_url: None,
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();

        // No DB key -> None (fail closed, no env fallback)
        let resolved = service.resolve_api_key(&provider).unwrap();
        assert!(resolved.is_none());
    }

    /// A keyed OpenRouter provider gets the registry's Jev rows on the first
    /// Models page load. A Jev Latest row saved under the older `jev-latest`
    /// spelling stays the only one: neither the load nor a sync listing
    /// `~typesafe/jev-latest` adds a second row. Other vendors' decision
    /// models arrive with their decision profile.
    #[tokio::test]
    async fn openrouter_decision_models_are_seeded_on_load_and_discovered_once() {
        use crate::domains::models::ModelService;
        use crate::kernel_imports::{Caller, OrgRole};
        use everruns_contracts::ServiceKind;
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let service = ModelSyncService::new(db.clone(), Arc::new(DriverRegistry::new()), None);
        let models = ModelService::new(db.clone());
        let caller = Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: format!("org_{DEFAULT_ORG_ID:032}"),
            user_id: None,
            role: OrgRole::Owner,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        };
        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenRouter decisions".to_string(),
                    provider_type: "openrouter".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(b"sealed".to_vec()),
                    settings: None,
                },
            )
            .await
            .unwrap();
        // Saved before OpenRouter's alias moved to `~typesafe/jev-latest`.
        db.create_model(
            DEFAULT_ORG_ID,
            CreateModelRow {
                provider_id: provider.id,
                model_id: "jev-latest".into(),
                display_name: "Jev Latest".into(),
                capabilities: vec!["decisions".into()],
                enabled: false,
                is_favorite: false,
                source: "predefined".into(),
                provider_metadata: None,
            },
        )
        .await
        .unwrap();
        let decision_ids = |listed: &[crate::domains::models::record::ModelWithProvider]| {
            let mut ids: Vec<_> = listed
                .iter()
                .filter(|m| m.service == ServiceKind::Decisions)
                .map(|m| m.model_id.clone())
                .collect();
            ids.sort();
            ids
        };

        let loaded = models
            .list_all_with_filters(&caller, None, true, false)
            .await
            .unwrap();
        assert_eq!(
            decision_ids(&loaded),
            [
                "google/gemini-decision-1",
                "google/gemini-decision-2",
                "jev-latest",
                "typesafe/jev-1.13",
                "typesafe/jev-1.14",
                "typesafe/jev-1.16"
            ]
        );

        let mut d1 = everruns_contracts::model::ModelProfile::minimal("LiquidAI: d1.1");
        d1.decisions = Some(
            everruns_contracts::model_profile_data::DecisionModelProfile {
                primitives: vec!["noul".into(), "choice".into(), "score".into()],
                calibrated: true,
                max_choice_options: Some(255),
                max_score_levels: Some(10),
                state_tokens: None,
                request_tokens: None,
            },
        );
        let listed =
            |id: &str, profile: Option<everruns_contracts::model::ModelProfile>| DiscoveredModel {
                model_id: id.to_string(),
                display_name: None,
                created_at: None,
                owned_by: None,
                capabilities: vec!["decisions".to_string()],
                discovered_profile: profile,
            };
        service
            .sync_models_to_db(
                &provider,
                &[
                    listed("~typesafe/jev-latest", None),
                    listed("typesafe/jev-1.13", None),
                    listed("liquid/d1.1", Some(d1)),
                ],
                Utc::now(),
            )
            .await
            .unwrap();

        let synced = models
            .list_all_with_filters(&caller, None, true, false)
            .await
            .unwrap();
        assert_eq!(
            decision_ids(&synced),
            [
                "google/gemini-decision-1",
                "google/gemini-decision-2",
                "jev-latest",
                "liquid/d1.1",
                "typesafe/jev-1.13",
                "typesafe/jev-1.14",
                "typesafe/jev-1.16"
            ]
        );
        let d1 = synced.iter().find(|m| m.model_id == "liquid/d1.1").unwrap();
        assert!(!d1.enabled);
        assert!(
            d1.profile
                .as_ref()
                .and_then(|p| p.decisions.as_ref())
                .is_some_and(|d| d.calibrated)
        );
    }

    // --- sync_all multi-org tests ---

    #[tokio::test]
    async fn test_sync_all_skips_keyless_providers_across_orgs() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, None);

        // DEFAULT_ORG_ID (1) is pre-created by in-memory store. Create a second org.
        let org2 = db
            .create_organization(CreateOrganizationRow {
                public_id: format!("org_{}", uuid::Uuid::now_v7().simple()),
                name: "Org 2".to_string(),
                created_by: None,
            })
            .await
            .unwrap();

        // Create providers in each org
        let _p1 = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI Org1".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();

        let _p2 = db
            .create_provider(
                org2.org_id,
                CreateProviderRow {
                    name: "Anthropic Org2".to_string(),
                    provider_type: "anthropic".to_string(),
                    base_url: None,
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();

        // sync_all walks both orgs, but a provider with no key has nothing to
        // sync: it is skipped rather than reported as a failure every interval
        // (Sentry EVERRUNS-A). Cross-org enumeration with keys configured is
        // covered by `test_sync_all_with_encrypted_keys_across_orgs`.
        let results = service.sync_all().await.unwrap();
        assert!(
            results.is_empty(),
            "keyless providers must be skipped, not reported as failed: {results:?}"
        );
    }

    #[tokio::test]
    async fn test_sync_all_with_encrypted_keys_across_orgs() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let encryption = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, Some(encryption.clone()));

        // DEFAULT_ORG_ID pre-exists; create second org
        let org2 = db
            .create_organization(CreateOrganizationRow {
                public_id: format!("org_{}", uuid::Uuid::now_v7().simple()),
                name: "Org 2".to_string(),
                created_by: None,
            })
            .await
            .unwrap();

        let enc_key1 = encryption.encrypt_string("sk-org1-key").unwrap();
        let enc_key2 = encryption.encrypt_string("sk-org2-key").unwrap();

        let p1 = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI Org1".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(enc_key1),
                    settings: None,
                },
            )
            .await
            .unwrap();

        let p2 = db
            .create_provider(
                org2.org_id,
                CreateProviderRow {
                    name: "Anthropic Org2".to_string(),
                    provider_type: "anthropic".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(enc_key2),
                    settings: None,
                },
            )
            .await
            .unwrap();

        // Verify resolve_api_key decrypts for both providers
        let key1 = service.resolve_api_key(&p1).unwrap();
        assert_eq!(key1, Some("sk-org1-key".to_string()));

        let key2 = service.resolve_api_key(&p2).unwrap();
        assert_eq!(key2, Some("sk-org2-key".to_string()));

        // sync_all should enumerate both orgs (actual sync will fail since
        // we don't have real API endpoints, but the providers are enumerated)
        let results = service.sync_all().await.unwrap();
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn sync_due_skips_providers_synced_within_max_age() {
        use everruns_core::DEFAULT_ORG_ID;

        let db = Arc::new(StorageBackend::test_database());
        let encryption = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let service = ModelSyncService::new(
            db.clone(),
            Arc::new(DriverRegistry::new()),
            Some(encryption.clone()),
        );
        let mut providers = Vec::new();
        for name in ["Fresh", "Old", "Never"] {
            providers.push(
                db.create_provider(
                    DEFAULT_ORG_ID,
                    CreateProviderRow {
                        name: name.to_string(),
                        provider_type: "openai".to_string(),
                        base_url: None,
                        api_key_encrypted: Some(encryption.encrypt_string("sk-test").unwrap()),
                        settings: None,
                    },
                )
                .await
                .unwrap(),
            );
        }
        let now = Utc::now();
        db.update_provider_last_synced(DEFAULT_ORG_ID, providers[0].id.uuid(), now)
            .await
            .unwrap();
        db.update_provider_last_synced(
            DEFAULT_ORG_ID,
            providers[1].id.uuid(),
            now - chrono::Duration::hours(25),
        )
        .await
        .unwrap();

        // Each attempted sync fails (no real endpoint); only which providers
        // were attempted matters here.
        let attempted: Vec<_> = service
            .sync_due(chrono::Duration::hours(24))
            .await
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(!attempted.contains(&providers[0].id));
        assert!(attempted.contains(&providers[1].id));
        assert!(attempted.contains(&providers[2].id));
    }

    // =========================================================================
    // Encrypted DB key model sync negative tests (EVE-57 / EVE-61)
    // =========================================================================

    #[tokio::test]
    async fn resolve_api_key_corrupted_encrypted_data_fails() {
        use everruns_core::DEFAULT_ORG_ID;
        let db = Arc::new(StorageBackend::test_database());
        let encryption = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, Some(encryption));
        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "Corrupt Provider".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(b"not-valid-encrypted-data".to_vec()),
                    settings: None,
                },
            )
            .await
            .unwrap();
        assert!(
            service.resolve_api_key(&provider).is_err(),
            "corrupted data must error"
        );
    }

    #[tokio::test]
    async fn resolve_api_key_wrong_key_id_fails() {
        use everruns_core::DEFAULT_ORG_ID;
        let db = Arc::new(StorageBackend::test_database());
        let enc_v1 = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let encrypted = enc_v1.encrypt_string("sk-secret").unwrap();
        let enc_v2 = Arc::new(
            EncryptionService::new(
                &crate::storage::encryption::generate_encryption_key("kek-v2"),
                &[],
            )
            .unwrap(),
        );
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, Some(enc_v2));
        let provider = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "Wrong Key Provider".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(encrypted),
                    settings: None,
                },
            )
            .await
            .unwrap();
        assert!(
            service.resolve_api_key(&provider).is_err(),
            "wrong key must error"
        );
    }

    #[tokio::test]
    async fn sync_all_provider_not_visible_cross_org() {
        use everruns_core::DEFAULT_ORG_ID;
        let db = Arc::new(StorageBackend::test_database());
        let registry = Arc::new(DriverRegistry::new());
        let service = ModelSyncService::new(db.clone(), registry, None);
        // Keyed: a provider with no key is skipped entirely, which would make
        // this assertion pass for the wrong reason.
        let _p1 = db
            .create_provider(
                DEFAULT_ORG_ID,
                CreateProviderRow {
                    name: "OpenAI".to_string(),
                    provider_type: "openai".to_string(),
                    base_url: None,
                    api_key_encrypted: Some(vec![1, 2, 3]),
                    settings: None,
                },
            )
            .await
            .unwrap();
        let _org2 = db
            .create_organization(CreateOrganizationRow {
                public_id: format!("org_{}", uuid::Uuid::now_v7().simple()),
                name: "Org 2".to_string(),
                created_by: None,
            })
            .await
            .unwrap();
        let results = service.sync_all().await.unwrap();
        assert_eq!(results.len(), 1, "org 2 has no providers");
    }
}
