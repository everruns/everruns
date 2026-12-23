//! Product composition is outside the generic storage/execution runtime.
use std::sync::Arc;
/// The Everruns deployment's native capability implementations. Platform,
/// Knowledge, Slack actions, Plugins, Poppy, the person's MCP servers,
/// scripts and dynamic MCP authorities are injected by the control plane.
pub fn capability_registry() -> Arc<everruns_core::capabilities::CapabilityRegistry> {
    Arc::new(
        everruns_capabilities::integrations_catalog::data_plane_capability_registry_for_grade(
            everruns_core::DeploymentGrade::from_env(),
        ),
    )
}
/// Preserve the deployment's native integrations while generic agentd embeds
/// only portable capabilities and operator-selected remote services.
pub fn host() -> everruns_agentd::StandardHost {
    product(everruns_agentd::StandardHost::new())
}

/// The product composition on top of `base`, for a deployment that builds
/// its own agentd host (its model drivers, its web search) and must keep the
/// native integrations generic agentd no longer carries.
pub fn product(base: everruns_agentd::StandardHost) -> everruns_agentd::StandardHost {
    base.with_capability_registry(capability_registry())
        .with_lease_cleanup(Arc::new(ProviderLeaseCleanup))
        .with_decision_model_executor(Arc::new(
            everruns_integrations::typesafe::BoundDecisionExecutor,
        ))
}

struct ProviderLeaseCleanup;
impl everruns_agentd::host::LeasedResourceCleanup for ProviderLeaseCleanup {
    fn cleanup<'a>(
        &'a self,
        resource: &'a everruns_contracts::runtime::LeasedResource,
        resolver: &'a dyn everruns_core::UserConnectionResolver,
        storage: &'a dyn everruns_core::session_services::SessionStorageStore,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<String>> {
        Box::pin(everruns_capabilities::leased_cleanup::cleanup_resource(
            resource, resolver, storage,
        ))
    }
}

/// Operator composition loaded once before the deployment accepts work.
/// A linked deployment requires the CP catalog; a standalone product host can
/// use the same `--capability-catalog` file flag as every generic embedder.
pub struct ConfiguredHost {
    inner: everruns_agentd::StandardHost,
    catalog: Option<Arc<everruns_contracts::runtime::capability_catalog::CapabilityCatalog>>,
}
impl everruns_agentd::Host for ConfiguredHost {
    fn lease_cleanup(&self) -> Option<Arc<dyn everruns_agentd::host::LeasedResourceCleanup>> {
        self.inner.lease_cleanup()
    }
    fn decision_model_executor(
        &self,
    ) -> Option<Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>>
    {
        self.inner.decision_model_executor()
    }

    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.inner.capability_registry()
    }
    fn capability_catalog(
        &self,
    ) -> Option<Arc<everruns_contracts::runtime::capability_catalog::CapabilityCatalog>> {
        self.catalog.clone()
    }
    fn agent(&self, definition: &serde_json::Value) -> Result<everruns::Agent, String> {
        self.inner.agent(definition)
    }
    fn agent_with(
        &self,
        definition: &serde_json::Value,
        orgs: Option<&everruns_agentd::host::OrgServices>,
    ) -> Result<everruns::Agent, String> {
        self.inner.agent_with(definition, orgs)
    }
    fn tools(&self) -> Vec<serde_json::Value> {
        self.inner.tools()
    }
    fn register_drivers(&self, drivers: &mut everruns::hosting::services::DriverRegistry) {
        self.inner.register_drivers(drivers)
    }
}
/// Fetch only from the deployment's configured controller, authenticated as
/// this plane. The bounded response is configuration, and contains no secrets.
pub async fn configured_host() -> anyhow::Result<ConfiguredHost> {
    configured_host_with(everruns_agentd::StandardHost::new()).await
}

/// [`configured_host`] over a deployment's own `base` host, which gets the
/// [`product`] composition.
pub async fn configured_host_with(
    base: everruns_agentd::StandardHost,
) -> anyhow::Result<ConfiguredHost> {
    let Some(root) = std::env::var("AGENTD_CONTROL_PLANE")
        .ok()
        .filter(|root| !root.is_empty())
    else {
        return Ok(ConfiguredHost {
            inner: product(base),
            catalog: None,
        });
    };
    // An explicit local catalog is loaded and validated by the generic CLI.
    if std::env::var_os("AGENTD_CAPABILITY_CATALOG").is_some()
        || std::env::args_os().any(|arg| {
            arg == "--capability-catalog"
                || arg.to_string_lossy().starts_with("--capability-catalog=")
        })
    {
        return Ok(ConfiguredHost {
            inner: product(base),
            catalog: None,
        });
    }
    let token = everruns_agentd::node_control::link_token().ok_or_else(|| {
        anyhow::anyhow!("linked hosted runtime requires AGENTD_DP_TOKEN for operator catalog")
    })?;
    configured_host_for_controller_with(base, &root, &token).await
}

/// Compose an embedded product runtime from its explicit controller API root.
/// Unlike the CLI entry point, this never reads process arguments or defers a
/// local catalog to CLI parsing. The controller and token belong to the caller.
pub async fn configured_host_for_controller(
    root: &str,
    token: &str,
) -> anyhow::Result<ConfiguredHost> {
    configured_host_for_controller_with(everruns_agentd::StandardHost::new(), root, token).await
}

/// [`configured_host_for_controller`] over a deployment's own `base` host.
pub async fn configured_host_for_controller_with(
    base: everruns_agentd::StandardHost,
    root: &str,
    token: &str,
) -> anyhow::Result<ConfiguredHost> {
    use everruns_contracts::runtime::capability_catalog::{CapabilityCatalog, MAX_CATALOG_BYTES};
    use futures::StreamExt;
    anyhow::ensure!(
        !token.is_empty(),
        "controller catalog requires a link token"
    );
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let response = http
        .get(format!(
            "{}/v1/injected/runtime-catalog",
            root.trim_end_matches('/')
        ))
        .bearer_auth(token)
        .send()
        .await?;
    anyhow::ensure!(
        response.status().is_success(),
        "controller runtime catalog unavailable ({}); deploy catalog producer before hosted runtime",
        response.status()
    );
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|bytes| bytes <= MAX_CATALOG_BYTES as u64),
        "controller runtime catalog exceeds byte limit"
    );
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= MAX_CATALOG_BYTES,
            "controller runtime catalog exceeds byte limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    let catalog: CapabilityCatalog = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid controller runtime catalog"))?;
    catalog.validate().map_err(anyhow::Error::msg)?;
    Ok(ConfiguredHost {
        inner: product(base),
        catalog: Some(Arc::new(catalog)),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
