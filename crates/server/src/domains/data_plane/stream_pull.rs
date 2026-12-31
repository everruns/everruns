//! The control plane reads its data planes' feed from agentd's stream
//! (`GET /v1/stream?shard=N`), as any controller does (agentd design,
//! "Talking to the CP").
//!
//! Decisions:
//! - One reader per (data plane, shard) across every server instance: a
//!   lease row (`dp_stream_leases`) a reader renews while it reads, which
//!   lapses when it stops. Shards are listed from the data plane
//!   (`/v1/stream/shards`), so a shard added later is read too.
//! - The read position is where the feed is stored (`dp_feed_sources`,
//!   the same cursor the pushed feed advanced), so switching a data plane
//!   from pushing its feed to serving its stream neither skips nor repeats
//!   a record. A reader that lost its lease mid-read only sends records the
//!   inbox already holds, which it skips under the source's row lock.
//! - Records go into the same durable inbox as before (`feed::enqueue`):
//!   everything after the read is unchanged. `Events` pointers stay
//!   pointers (`events=pointers`); the workers read their events from the
//!   session's history, as they did.
//! - Health stays inline: a population too large for one record stops the
//!   shard's reader with an error in the log rather than dropping it.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use anyhow::Context as _;
use base64::Engine as _;
use everruns_contracts::dataplane::{
    FEED_INGEST_MAX_BYTES, FEED_INGEST_MAX_RECORDS, FeedBatch, FeedRecord,
};
use serde_json::Value;

use super::ControlPlane;
use crate::storage::DataPlaneRow;

/// How long a reader holds a shard without renewing.
const LEASE_SECS: i64 = 45;
/// How long one read waits for new records.
const WAIT_SECS: u64 = 20;
/// How often the supervisor looks for planes and shards to read.
const SCAN: Duration = Duration::from_secs(15);
/// Records asked for in one read: one feed ingest batch, the most agentd
/// answers. A reader catching up after an outage then needs few requests.
const PAGE: usize = FEED_INGEST_MAX_RECORDS;

/// Read every data plane shard this instance can lease, until the process
/// stops.
pub async fn run(cp: ControlPlane) {
    let holder = format!(
        "{}-{}",
        std::env::var("HOSTNAME").unwrap_or_else(|_| "server".into()),
        uuid::Uuid::new_v4().simple()
    );
    let mut readers: HashMap<(String, u64), tokio::task::JoinHandle<()>> = HashMap::new();
    loop {
        readers.retain(|_, reader| !reader.is_finished());
        match shards(&cp).await {
            Ok(found) => {
                for (row, shard) in found {
                    let key = (row.data_plane_id.clone(), shard);
                    if readers.contains_key(&key) {
                        continue;
                    }
                    let cp = cp.clone();
                    let holder = holder.clone();
                    readers.insert(
                        key,
                        tokio::spawn(async move {
                            if let Err(error) = read_shard(&cp, &row, shard, &holder).await {
                                tracing::warn!(plane = %row.data_plane_id, shard, error = %error.with_causes(), "data plane stream reader stopped");
                            }
                        }),
                    );
                }
            }
            Err(error) => {
                tracing::debug!(
                    error = %error.with_causes(),
                    "data plane streams not listed"
                )
            }
        }
        tokio::time::sleep(SCAN).await;
    }
}

/// Every (plane, shard) with orgs on it.
async fn shards(cp: &ControlPlane) -> anyhow::Result<Vec<(DataPlaneRow, u64)>> {
    let mut out = Vec::new();
    for row in cp.db.dp_planes_in_use().await? {
        let token = super::credentials::link_for(cp, &row.data_plane_id)
            .await?
            .token;
        let mut request = cp
            .http
            .get(format!("{}/v1/stream/shards", row.url))
            .timeout(Duration::from_secs(10));
        if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        let listed: Value = match request.send().await.and_then(|r| r.error_for_status()) {
            Ok(response) => response.json().await?,
            Err(error) => {
                tracing::debug!(plane = %row.data_plane_id, error = %error.with_causes(), "data plane stream not served");
                continue;
            }
        };
        for shard in listed["shards"].as_array().into_iter().flatten() {
            if let Some(shard) = shard.as_u64() {
                out.push((row.clone(), shard));
            }
        }
    }
    Ok(out)
}

/// Read `shard` of `row` while this instance holds its lease.
async fn read_shard(
    cp: &ControlPlane,
    row: &DataPlaneRow,
    shard: u64,
    holder: &str,
) -> anyhow::Result<()> {
    let plane = row.data_plane_id.as_str();
    let source = format!("shard-{shard}");
    let lease = shard.to_string();
    if !cp
        .db
        .dp_stream_lease(plane, &lease, holder, LEASE_SECS)
        .await?
    {
        return Ok(());
    }
    tracing::info!(plane, shard, "reading the data plane's stream");
    let result = read_leased(cp, row, shard, &source, holder).await;
    let _ = cp.db.dp_stream_release(plane, &lease, holder).await;
    result
}

async fn read_leased(
    cp: &ControlPlane,
    row: &DataPlaneRow,
    shard: u64,
    source: &str,
    holder: &str,
) -> anyhow::Result<()> {
    let plane = row.data_plane_id.as_str();
    let lease = shard.to_string();
    let token = super::credentials::link_for(cp, plane).await?.token;
    let cursor_key = cp.db.dp_feed_cursor(source, plane).await?;
    let mut cursor = start(cp, &cursor_key, source).await?;
    loop {
        if !cp
            .db
            .dp_stream_lease(plane, &lease, holder, LEASE_SECS)
            .await?
        {
            return Ok(());
        }
        let mut request = cp
            .http
            .get(format!("{}/v1/stream", row.url))
            .query(&[
                ("shard", shard.to_string()),
                ("after", cursor.clone()),
                ("limit", PAGE.to_string()),
                ("wait", WAIT_SECS.to_string()),
                ("events", "pointers".into()),
            ])
            .timeout(Duration::from_secs(WAIT_SECS + 30));
        if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let reason = everruns_contracts::http_body::error_text(response).await;
            anyhow::bail!("the stream answered HTTP {status}: {reason}");
        }
        let page: Value = response.json().await?;
        let next = page["cursor"]
            .as_str()
            .context("a stream page without a cursor")?
            .to_owned();
        let records = page["data"].as_array().cloned().unwrap_or_default();
        for batch in batches(plane, source, records)? {
            super::feed::enqueue_pulled(cp, batch, cursor_key.clone()).await?;
        }
        cursor = next;
    }
}

/// The stream cursor of where `cursor_key`'s feed is stored.
async fn start(cp: &ControlPlane, cursor_key: &str, source: &str) -> anyhow::Result<String> {
    let Some((incarnation, index, ordinal)) = cp.db.dp_feed_latest_position(cursor_key).await?
    else {
        return Ok(String::new());
    };
    let mut positions: BTreeMap<String, (u64, u64, u32)> = BTreeMap::new();
    positions.insert(
        source.to_owned(),
        (
            u64::try_from(incarnation)?,
            u64::try_from(index)?,
            u32::try_from(ordinal)?,
        ),
    );
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&positions)?))
}

/// A page's records as feed batches: one per incarnation run, each within
/// the inbox's record and byte limits.
fn batches(plane: &str, source: &str, records: Vec<Value>) -> anyhow::Result<Vec<FeedBatch>> {
    let mut out: Vec<FeedBatch> = Vec::new();
    let mut bytes = 0usize;
    for mut value in records {
        let incarnation = value["incarnation"]
            .as_u64()
            .context("a stream record without its incarnation")?;
        if let Some(fields) = value.as_object_mut() {
            for stream_only in ["shard", "incarnation", "namespace", "events"] {
                fields.remove(stream_only);
            }
        }
        let size = serde_json::to_vec(&value)?.len();
        let record: FeedRecord = serde_json::from_value(value)?;
        let fits = out.last().is_some_and(|batch| {
            batch.incarnation == incarnation
                && batch.records.len() < FEED_INGEST_MAX_RECORDS
                && bytes + size + 1024 < FEED_INGEST_MAX_BYTES
        });
        if !fits {
            out.push(FeedBatch {
                data_plane: plane.to_owned(),
                source: source.to_owned(),
                incarnation,
                records: Vec::new(),
            });
            bytes = 0;
        }
        bytes += size;
        if let Some(batch) = out.last_mut() {
            batch.records.push(record);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stream_records_become_batches_per_incarnation() {
        let record = |incarnation: u64, index: u64| {
            json!({
                "shard": "shard-0", "incarnation": incarnation, "namespace": "org_1",
                "index": index, "ordinal": 0, "org_id": "org_1", "at_unix_ms": 1,
                "type": "ConfigApplied", "version": index,
            })
        };
        let out = batches(
            "p",
            "shard-0",
            vec![record(1, 1), record(1, 2), record(2, 1)],
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].records.len(), 2);
        assert_eq!(out[0].incarnation, 1);
        assert_eq!(out[1].incarnation, 2);
        assert_eq!(out[1].records[0].index, 1);
        assert_eq!(out[0].data_plane, "p");
    }
}
