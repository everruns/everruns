//! An org's config as calls to agentd's namespace API (agentd design,
//! "Namespaces"): the outbox keeps the org's config as items
//! (`dp_config_items`), and a delivery turns the items that changed into
//! the namespace's own resources.
//!
//! Decisions:
//! - The control plane is an ordinary controller. It sends values, not
//!   sealed secrets: agentd seals each secret with the namespace's key as
//!   it takes it. The control plane still seals its own copy (the items
//!   it keeps) and opens it here to send it.
//! - The namespace's key is the org's data key, given when the namespace is
//!   created, so what agentd seals for the controller (a token it
//!   refreshed, on the stream) opens here as before.
//! - A connection travels with its token secret (`connection` on the
//!   secret's PUT); a setting (`setting:{key}`) and the runtime policy are
//!   namespace settings; the policy's event taps are the namespace's
//!   `stream_events`.
//! - Every call is idempotent: an agent PUT with the same definition
//!   changes nothing, a secret PUT stores the value again, a DELETE of
//!   something gone succeeds. A delivery that failed halfway is sent
//!   again whole.

use std::collections::BTreeMap;

use base64::Engine as _;
use everruns_contracts::dataplane::{self as dp, ConfigChange, ConfigUpdate};
use everruns_contracts::dataplane_seal as seal;
use reqwest::Method;
use serde_json::{Value, json};

use super::{ControlPlane, DataPlane};

/// The prefix of a namespace setting's connection id.
const SETTING: &str = "setting:";

/// A path segment: secret and setting names are the control plane's own ids.
fn segment(name: &str) -> String {
    urlencoding::encode(name).into_owned()
}

/// `PUT /v1/namespaces/{org}`: create the namespace with the org's data key
/// as its own, or check that it already has that key.
pub async fn ensure_namespace(
    plane: &dyn DataPlane,
    public: &str,
    data_key: &seal::Key,
) -> anyhow::Result<()> {
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data_key);
    plane
        .namespace(public, Method::PUT, "", Some(&json!({ "key": key })))
        .await?;
    Ok(())
}

/// Apply `update`'s changes to the org's namespace.
pub async fn apply(
    cp: &ControlPlane,
    plane: &dyn DataPlane,
    org_id: i64,
    public: &str,
    data_key: &seal::Key,
    update: &ConfigUpdate,
) -> anyhow::Result<()> {
    plane.check_features(&update.required_features()?).await?;
    let mut secrets: BTreeMap<String, dp::SealedSecret> = BTreeMap::new();
    let mut connections: Vec<dp::Connection> = Vec::new();
    let mut rest = Vec::new();
    for value in &update.changes {
        match ConfigChange::parse(value) {
            Some(ConfigChange::Secret(secret)) => {
                secrets.insert(secret.secret_id.clone(), secret);
            }
            Some(ConfigChange::Connection(connection)) => connections.push(connection),
            Some(change) => rest.push(change),
            None => tracing::warn!(org_id, "a config change of an unknown kind is not sent"),
        }
    }
    // Connections first, each with its token secret.
    for connection in connections {
        if let Some(key) = connection.connection_id.strip_prefix(SETTING) {
            plane
                .namespace(
                    public,
                    Method::PUT,
                    &format!("/settings/{}", segment(key)),
                    Some(&connection.settings),
                )
                .await?;
            continue;
        }
        let secret = match secrets.remove(&connection.token_secret_id) {
            Some(secret) => Some(secret),
            None => held_secret(cp, org_id, &connection.token_secret_id).await?,
        };
        let Some(secret) = secret else {
            tracing::warn!(org_id, connection = %connection.connection_id, "a connection without its token secret is not sent");
            continue;
        };
        let refresh = match connection.refresh_owner {
            dp::RefreshOwner::DataPlane => "agentd",
            dp::RefreshOwner::ControlPlane => "controller",
        };
        let body = json!({
            "value": value_of(data_key, public, &secret)?,
            "connection": {
                "id": connection.connection_id,
                "kind": connection.kind,
                "settings": connection.settings,
                "refresh": refresh,
            },
        });
        put_secret(plane, public, &secret.secret_id, &body).await?;
    }
    for secret in secrets.into_values() {
        let body = json!({ "value": value_of(data_key, public, &secret)? });
        put_secret(plane, public, &secret.secret_id, &body).await?;
    }
    let refresh = rest
        .iter()
        .any(|change| matches!(change, ConfigChange::Agent(_)))
        && plane.supports_injected_runtime().await?;
    for change in rest {
        match change {
            ConfigChange::Agent(mut agent) => {
                if refresh {
                    crate::injected::refresh_for_delivery(&mut agent.package)?;
                }
                let body = json!({ "definition": agent.package, "catalog": agent.card });
                plane
                    .namespace(
                        public,
                        Method::PUT,
                        &format!("/agents/{}", segment(&agent.agent_id)),
                        Some(&body),
                    )
                    .await?;
            }
            ConfigChange::Policy(policy) => {
                plane
                    .namespace(
                        public,
                        Method::PUT,
                        "",
                        Some(&json!({ "stream_events": policy.events })),
                    )
                    .await?;
            }
            ConfigChange::RuntimePolicy(policy) => {
                plane
                    .namespace(
                        public,
                        Method::PUT,
                        "/settings/runtime",
                        Some(&serde_json::to_value(policy)?),
                    )
                    .await?;
            }
            ConfigChange::Removal { of, id } => {
                let path = match of.as_str() {
                    "agent" => format!("/agents/{}", segment(&id)),
                    "secret" => format!("/secrets/{}", segment(&id)),
                    "connection" => match id.strip_prefix(SETTING) {
                        Some(key) => format!("/settings/{}", segment(key)),
                        // A connection's token secret has the connection's
                        // id (`providers.rs`, `mcp.rs`): deleting the secret
                        // takes the connection with it.
                        None => format!("/secrets/{}", segment(&id)),
                    },
                    _ => continue,
                };
                plane.namespace(public, Method::DELETE, &path, None).await?;
            }
            ConfigChange::Secret(_) | ConfigChange::Connection(_) => {}
        }
    }
    Ok(())
}

async fn put_secret(
    plane: &dyn DataPlane,
    public: &str,
    name: &str,
    body: &Value,
) -> anyhow::Result<()> {
    plane
        .namespace(
            public,
            Method::PUT,
            &format!("/secrets/{}", segment(name)),
            Some(body),
        )
        .await?;
    Ok(())
}

/// The secret `id` this control plane holds for the org.
async fn held_secret(
    cp: &ControlPlane,
    org_id: i64,
    id: &str,
) -> anyhow::Result<Option<dp::SealedSecret>> {
    let Some(body) = cp
        .db
        .dp_item(org_id, "secret", id)
        .await?
        .and_then(|item| item.body)
    else {
        return Ok(None);
    };
    Ok(match ConfigChange::parse(&body) {
        Some(ConfigChange::Secret(secret)) => Some(secret),
        _ => None,
    })
}

/// A sealed secret's value, as text.
fn value_of(
    data_key: &seal::Key,
    public: &str,
    secret: &dp::SealedSecret,
) -> anyhow::Result<String> {
    anyhow::ensure!(
        secret.source == dp::SecretSource::Stored,
        "secret {} is not a stored value",
        secret.secret_id
    );
    let plain = seal::unseal(data_key, public, secret)
        .map_err(|e| anyhow::anyhow!("secret {}: {e}", secret.secret_id))?;
    String::from_utf8(plain).map_err(|_| anyhow::anyhow!("secret {} is not text", secret.secret_id))
}
