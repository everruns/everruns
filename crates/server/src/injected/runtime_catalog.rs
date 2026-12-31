//! Export deployment composition only to an authenticated plane operator.
//! No tenant's credentials, actors, records or arbitrary tool calls are served.
use super::*;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::capability_catalog::{CapabilityCatalog, CapabilityMapping};
use serde_json::{Value, json};
/// Hosted capabilities the server serves under their own ids.
pub(super) const SERVED_WHOLE: &[&str] = &[
    everruns_capabilities::capabilities::SLACK_CAPABILITY_ID,
    "knowledge",
    everruns_capabilities::capabilities::PLUGINS_CAPABILITY_ID,
    everruns_capabilities::capabilities::POPPY_CLIENT_CAPABILITY_ID,
    everruns_capabilities::capabilities::self_setup::SELF_SETUP_CAPABILITY_ID,
    everruns_capabilities::capabilities::personal_browser::PERSONAL_BROWSER_CAPABILITY_ID,
    everruns_integrations::openrouter::MODEL_SCOUT_CAPABILITY_ID,
    everruns_integrations::openrouter::OPENROUTER_WORKSPACE_CAPABILITY_ID,
];

pub(super) fn catalog(
    served: &[InjectedCapabilityDefinition],
) -> anyhow::Result<CapabilityCatalog> {
    let mut mappings = Vec::new();
    if let Some(platform) = served
        .iter()
        .find(|definition| definition.name() == platform_chat::NAME)
    {
        for surface in [Some("native"), Some("shell"), None] {
            let mut target = platform.clone();
            target.capability.system_prompt =
                everruns_capabilities::capabilities::platform::prompt_for_config(
                    &surface
                        .map(|surface| json!({"surface":surface}))
                        .unwrap_or_default(),
                );
            mappings.push(CapabilityMapping {
                source: "platform".into(),
                when: surface
                    .map(|surface| {
                        std::collections::BTreeMap::from([("surface".into(), json!(surface))])
                    })
                    .unwrap_or_default(),
                target,
            });
        }
    }
    if let Some(personal) = served
        .iter()
        .find(|definition| definition.name() == user_mcp_chat::NAME)
    {
        // Explicit selectors include absent values, so every legacy config
        // has one unambiguous presentation and repeated projection is stable.
        for manage in [Value::Null, json!(false), json!(true)] {
            for connect in [Value::Null, json!(false), json!(true)] {
                let selector = std::collections::BTreeMap::from([
                    ("manage".into(), manage.clone()),
                    (
                        everruns_core::mcp::USER_MCP_CONNECT_SETTING.into(),
                        connect.clone(),
                    ),
                ]);
                let mut target = personal.clone();
                target.capability.system_prompt =
                    everruns_capabilities::capabilities::user_mcp::prompt_for_config(
                        &serde_json::to_value(&selector)?,
                    );
                mappings.push(CapabilityMapping {
                    source: "user_mcp".into(),
                    when: selector,
                    target,
                });
            }
        }
    }
    if let Some(metadata) = served
        .iter()
        .find(|definition| definition.name() == "dreaming_metadata")
    {
        mappings.push(CapabilityMapping {
            source: "dreaming".into(),
            when: Default::default(),
            target: metadata.clone(),
        });
    }
    // Ordinary injected capabilities also regain the current server-owned
    // declaration. Agent-authored endpoints never become catalog authority.
    for definition in served.iter().filter(|definition| {
        definition.name() != platform_chat::NAME
            && definition.name() != saved_scripts::NAME
            && definition.name() != user_mcp_chat::NAME
            && definition.name() != super::runtime_authority::NAME
    }) {
        mappings.push(CapabilityMapping {
            source: definition.id(),
            when: Default::default(),
            target: definition.clone(),
        });
        // A hosted capability served whole: a bare `{name}` a node meets
        // (a definition from before this server rewrote it, a node-built
        // child) binds to the served copy, since data planes no longer carry
        // its native code (`register_served_capabilities`).
        if SERVED_WHOLE.contains(&definition.name()) {
            mappings.push(CapabilityMapping {
                source: definition.name().to_string(),
                when: Default::default(),
                target: definition.clone(),
            });
        }
    }
    let always = served
        .iter()
        .filter(|definition| {
            definition.attach
                == everruns_contracts::runtime::capabilities::injected::InjectedAttach::Always
                && !definition.capability.runtime_services.is_empty()
                && definition.match_labels.is_empty()
        })
        .cloned()
        .collect();
    let catalog = CapabilityCatalog {
        version: 1,
        hooks: everruns_contracts::runtime::capability_catalog::RuntimeHooks {
            turn_discovery: endpoint(served, "turn_mcp"),
            credentials: endpoint(
                served,
                everruns_contracts::runtime::capabilities::injected::CREDENTIALS,
            ),
            authority: endpoint(served, super::runtime_authority::NAME),
        },
        mappings,
        always,
    };
    catalog.validate().map_err(anyhow::Error::msg)?;
    Ok(catalog)
}
pub(super) async fn download(
    State(state): State<Arc<InjectedCapabilities>>,
    headers: HeaderMap,
) -> Response {
    let Some(cp) = state.data_plane_trust.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(token) = bearer(&headers) else {
        return unauthorized();
    };
    match crate::domains::data_plane::credentials::known_token(cp, token).await {
        Ok(true) => {}
        _ => return unauthorized(),
    }
    match catalog(&state.definitions()) {
        Ok(mut catalog) => {
            // A new sender needs canonical protocol5 provenance. Legacy sessions
            // acquire it only from the negotiated durable CP publication, never
            // from pre5 transient hydration. Existing injected refs still rebind.
            catalog
                .always
                .retain(|d| !d.capability.runtime_services.conversation_sender);
            Json(catalog).into_response()
        }
        Err(error) => {
            tracing::warn!(error = %error.with_causes(),"runtime catalog is unavailable");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

fn endpoint(
    served: &[InjectedCapabilityDefinition],
    name: &str,
) -> Option<everruns_contracts::runtime::capability_catalog::RuntimeMcpEndpoint> {
    let definition = served.iter().find(|definition| definition.name() == name)?;
    Some(
        everruns_contracts::runtime::capability_catalog::RuntimeMcpEndpoint {
            name: name.into(),
            url: definition.server.url.clone(),
        },
    )
}
