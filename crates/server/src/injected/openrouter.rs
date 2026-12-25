// The model catalog (`model_scout`) and the org's OpenRouter workspace
// (`openrouter_workspace`) served whole to data planes.
//
// Decision (2026-12-24, agentd placement cleanup): both call OpenRouter with
// the organization's OpenRouter provider key, which only this server holds.
// Serving them here keeps that key off every data plane node, and leaves
// plain agentd with no Everruns product code for them. The tools are the
// capabilities' own; only their credential store is this server's.

use super::hosted::HostedService;
use super::knowledge_base::SessionCapabilityConfig;
use crate::services::ProviderResolverService;
use crate::storage::{EncryptionService, StorageBackend};
use everruns_core::capabilities::Capability;
use std::sync::Arc;

/// One served OpenRouter capability: its tools read the session's org key
/// through the server's provider resolver.
pub fn service(
    capability: Arc<dyn Capability>,
    base_url: &str,
    configs: Arc<dyn SessionCapabilityConfig>,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
) -> HostedService {
    let resolver = Arc::new(ProviderResolverService::new(db, encryption));
    HostedService::new(
        capability,
        base_url,
        configs,
        Arc::new(move |context, _, org, _| {
            context.with_provider_credential_store(
                crate::worker_link::direct_worker_adapters::decision_models::org_provider_credential_store(
                    resolver.clone(),
                    everruns_core::organization::org_internal_id_from_public(org),
                ),
            )
        }),
    )
}

/// Both OpenRouter capabilities.
pub fn services(
    base_url: &str,
    configs: Arc<dyn SessionCapabilityConfig>,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
) -> [HostedService; 2] {
    [
        service(
            Arc::new(everruns_integrations::openrouter::ModelScoutCapability),
            base_url,
            configs.clone(),
            db.clone(),
            encryption.clone(),
        ),
        service(
            Arc::new(everruns_integrations::openrouter::OpenRouterWorkspaceCapability),
            base_url,
            configs,
            db,
            encryption,
        ),
    ]
}
