//! Negotiated multipart transport; primary Raft record/ordinal stay unchanged.
use super::feed_worker::{FeedGate, Idle};
use super::{ControlPlane, feed};
use crate::storage::transaction;
use everruns_contracts::dataplane::{
    FEED_HEALTH_MAX_BYTES, FEED_HEALTH_MAX_PARTS, FeedBatch, FeedHealthPart, FeedRecord,
    HEALTH_PART_ORGS, HealthOrgDigest, Record,
};

pub fn validate(part: &FeedHealthPart) -> anyhow::Result<()> {
    i64::try_from(part.incarnation)?;
    i64::try_from(part.record.index)?;
    anyhow::ensure!(part.record.index > 0, "Health position must be positive");
    anyhow::ensure!(
        part.org_count <= u64::from(FEED_HEALTH_MAX_PARTS) * HEALTH_PART_ORGS as u64,
        "Health population exceeds negotiated part limit; preserve source and upgrade the transport"
    );
    anyhow::ensure!(
        part.population_sha256.len() == 64
            && part
                .population_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "invalid Health population digest"
    );
    let Record::Health { orgs, .. } = &part.record.record else {
        anyhow::bail!("expected Health record")
    };
    anyhow::ensure!(
        serde_json::to_vec(part)?.len() <= FEED_HEALTH_MAX_BYTES,
        "Health part byte limit exceeded"
    );
    let mut header = part.record.clone();
    if let Record::Health { orgs, .. } = &mut header.record {
        orgs.clear();
    }
    anyhow::ensure!(
        serde_json::to_vec(&header)?.len() <= 65536,
        "Health header byte limit exceeded"
    );
    if let Some(index) = part.part_index {
        anyhow::ensure!(
            index < FEED_HEALTH_MAX_PARTS,
            "Health part index exceeds limit"
        );
        let offset = u64::from(index) * HEALTH_PART_ORGS as u64;
        anyhow::ensure!(offset < part.org_count, "unexpected Health population part");
        let expected = (part.org_count - offset).min(HEALTH_PART_ORGS as u64) as usize;
        anyhow::ensure!(
            orgs.len() == expected,
            "Health part must contain {expected} orgs"
        );
        let mut digest = HealthOrgDigest::new();
        let mut seen = std::collections::HashSet::new();
        for org in orgs {
            anyhow::ensure!(org.org_id.len() <= 1024, "Health org identity too long");
            anyhow::ensure!(seen.insert(&org.org_id), "duplicate Health org within part");
            digest.push(org);
        }
        anyhow::ensure!(
            part.part_sha256.as_deref() == Some(digest.finish().as_str()),
            "Health part digest mismatch"
        );
    } else {
        anyhow::ensure!(
            orgs.is_empty() && part.part_sha256.is_none(),
            "Health finalize must carry only the header"
        );
    }
    Ok(())
}

/// Shares the feed workers' gate (`feed_worker::FeedGate`) and idle backoff.
pub async fn run(cp: ControlPlane, gate: FeedGate) {
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..4 {
        let cp = cp.clone();
        let gate = gate.clone();
        workers.spawn(async move {
            let mut idle = Idle::new();
            loop {
                let worked = {
                    let _permit = gate.enter().await;
                    process_one(&cp).await
                };
                match worked {
                    Ok(true) => idle.reset(),
                    Ok(false) => idle.wait().await,
                    Err(error) => {
                        tracing::warn!(%error,"durable Health part retained for retry");
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
            }
        });
    }
    if let Some(result) = workers.join_next().await {
        tracing::error!(?result, "Health worker stopped unexpectedly");
    }
}

pub async fn process_one(cp: &ControlPlane) -> anyhow::Result<bool> {
    let mut failed_id = None;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        transaction::scope(
            &cp.db,
            async {
                let Some(row) = cp.db.dp_claim_health().await? else {
                    return Ok(false);
                };
                failed_id = Some(row.id);
                let record: FeedRecord = serde_json::from_value(row.body)?;
                let batch = FeedBatch {
                    data_plane: row.data_plane,
                    source: row.shard,
                    incarnation: 0,
                    records: vec![],
                };
                feed::store_health(cp, &batch, &record, &row.source, Some(&row.report_id), true)
                    .await?;
                cp.db.dp_complete_health(row.id).await?;
                Ok(true)
            },
            |error| error,
        ),
    )
    .await;
    let error = match result {
        Ok(Ok(worked)) => return Ok(worked),
        Ok(Err(error)) => error,
        Err(_) => anyhow::anyhow!("Health processing exceeded deadline"),
    };
    if let Some(id) = failed_id {
        cp.db.dp_retry_health(id, &format!("{error:#}")).await?;
    }
    Err(error)
}
