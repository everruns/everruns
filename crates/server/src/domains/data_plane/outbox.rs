//! Delivers v2 orgs' config to their data planes (cp-dp-protocol.md,
//! "Config").
//!
//! Decisions:
//! - One dispatcher per server; an org is delivered by whichever server
//!   takes it, and a delivery is idempotent (versions apply once), so two
//!   servers racing on one org cost a duplicate request, never a wrong
//!   config.
//! - An org not yet enabled on its data plane gets its namespace first
//!   (`PUT /v1/namespaces/{org}` with its data key as the namespace's
//!   key), then its config, as namespace calls (`namespace_sync.rs`).
//! - A new control plane epoch sends every live item again; otherwise a
//!   delivery sends the items changed since the version last delivered.

use everruns_contracts::error_causes::WithCauses as _;
use std::time::Duration;

use everruns_contracts::dataplane::{ConfigChange, ConfigUpdate};
use futures::StreamExt;
use serde_json::Value;

use super::{ControlPlane, org_public};
use crate::storage::{DP_CONFIG_CHANNEL, DpOrgRow};

/// The fallback poll when no notification arrives.
const POLL: Duration = Duration::from_secs(1);
/// Orgs delivered per pass.
const BATCH: i64 = 64;
/// Orgs delivered concurrently within a pass.
const DELIVERIES_AT_ONCE: usize = 4;

/// Deliver due orgs until the process stops.
pub async fn run_dispatcher(cp: ControlPlane) {
    tokio::spawn(super::runtime_refresh::run(cp.clone()));
    let mut listener = match sqlx::postgres::PgListener::connect_with(cp.db.background_pool()).await
    {
        Ok(mut listener) => match listener.listen(DP_CONFIG_CHANNEL).await {
            Ok(()) => Some(listener),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "data plane config: no LISTEN, polling only");
                None
            }
        },
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "data plane config: no LISTEN, polling only");
            None
        }
    };
    loop {
        if let Err(error) = deliver_due(&cp).await {
            tracing::warn!(error = %error.with_causes(), "data plane config not delivered");
        }
        // Settings whose sync failed after their change committed are
        // still owed (`org_settings::sync_owed`); syncing them puts config
        // changes in the outbox, which the next pass delivers.
        if let Err(error) = super::org_settings::sync_owed(&cp).await {
            tracing::warn!(error = %error.with_causes(), "data plane org settings not synced");
        }
        match listener.as_mut() {
            Some(listener) => {
                let _ = tokio::time::timeout(POLL, listener.recv()).await;
            }
            None => tokio::time::sleep(POLL).await,
        }
    }
}

/// One pass: every org that is behind and due.
pub async fn deliver_due(cp: &ControlPlane) -> anyhow::Result<usize> {
    let epoch = cp.db.dp_epoch().await?;
    let due = cp.db.dp_orgs_due(epoch, BATCH).await?;
    let n = due.len();
    // Decision: a few orgs at a time, not the whole batch at once. The
    // dispatcher runs on the background pool; 64 deliveries in parallel
    // took every one of its connections whenever many orgs fell due
    // together (an epoch change, a platform agent republish).
    futures::stream::iter(due)
        .for_each_concurrent(DELIVERIES_AT_ONCE, |org| async move {
            if let Err(error) = deliver(cp, &org, epoch).await {
                tracing::debug!(org_id = org.org_id, error = %error.with_causes(), "data plane config delivery failed");
                let _ = cp
                    .db
                    .dp_delivery_failed(org.org_id, &format!("{error:#}"))
                    .await;
            }
        })
        .await;
    Ok(n)
}

/// Bring `org`'s data plane up to its current config.
pub async fn deliver(cp: &ControlPlane, org: &DpOrgRow, epoch: i64) -> anyhow::Result<()> {
    let plane = super::for_org(cp, org.org_id).await?;
    let public = org_public(org.org_id);
    let data_key = cp.data_key(org)?;
    if !org.enabled {
        super::namespace_sync::ensure_namespace(plane.as_ref(), &public, &data_key).await?;
        cp.db.dp_set_org_enabled(org.org_id).await?;
    }
    let full = org.delivered_epoch != epoch;
    let update = build(cp, org, epoch, full).await?;
    super::namespace_sync::apply(cp, plane.as_ref(), org.org_id, &public, &data_key, &update)
        .await?;
    cp.db
        .dp_delivered(org.org_id, epoch, update.version as i64)
        .await
}

/// The update that brings the data plane from what it applied to now.
async fn build(
    cp: &ControlPlane,
    org: &DpOrgRow,
    epoch: i64,
    full: bool,
) -> anyhow::Result<ConfigUpdate> {
    let (items, base) = if full {
        (cp.db.dp_items_live(org.org_id).await?, 0)
    } else {
        (
            cp.db
                .dp_items_since(org.org_id, org.delivered_version)
                .await?,
            org.delivered_version,
        )
    };
    let version = items
        .iter()
        .map(|item| item.version)
        .max()
        .unwrap_or(org.version)
        .max(org.version);
    let changes: Vec<Value> = items
        .into_iter()
        .map(|item| match item.body {
            Some(body) => body,
            None => ConfigChange::Removal {
                of: item.kind,
                id: item.item_id,
            }
            .to_value(),
        })
        .collect();
    Ok(ConfigUpdate {
        epoch: epoch as u64,
        version: version as u64,
        base_version: base as u64,
        changes,
    })
}
