//! Bounded multipart custody at one unchanged logical Health position.
use super::Database;
use everruns_contracts::dataplane::{
    FeedAck, FeedHealthPart, FeedHealthPartAck, HealthPartsDigest, Record,
};
use futures::TryStreamExt;
use serde_json::Value;

#[derive(sqlx::FromRow)]
pub struct DpFeedHealthRecord {
    pub id: i64,
    pub source: String,
    pub data_plane: String,
    pub shard: String,
    pub report_id: String,
    pub body: Value,
}

impl Database {
    pub async fn dp_enqueue_health(
        &self,
        part: &FeedHealthPart,
        cursor: &str,
    ) -> anyhow::Result<FeedHealthPartAck> {
        let inc = i64::try_from(part.incarnation)?;
        let pos = (
            i64::try_from(part.record.index)?,
            i64::from(part.record.ordinal),
        );
        let mut header = part.record.clone();
        let Record::Health { orgs, .. } = &mut header.record else {
            anyhow::bail!("expected Health");
        };
        orgs.clear();
        let header = serde_json::to_value(header)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO dp_feed_sources (source,incarnation,stored_index,stored_ordinal) VALUES ($1,$2,0,0) ON CONFLICT DO NOTHING")
            .bind(cursor).bind(inc).execute(&mut *tx).await?;
        let stored: (i64,i64) = sqlx::query_as("SELECT stored_index,stored_ordinal FROM dp_feed_sources WHERE source=$1 AND incarnation=$2 FOR UPDATE")
            .bind(cursor).bind(inc).fetch_one(&mut *tx).await?;
        let ack = |stored: (i64, i64), next_part, complete| FeedHealthPartAck {
            feed: FeedAck {
                source: part.source.clone(),
                incarnation: part.incarnation,
                stored_through: (stored.0 as u64, stored.1 as u32),
                archive_now: false,
            },
            stored_part: part.part_index,
            next_part,
            complete,
        };
        if pos <= stored {
            return Ok(ack(stored, 0, true));
        }
        let assembly: Option<(i64,i64,bool,i64,String,i32)> = sqlx::query_as(
            "SELECT record_index,record_ordinal,header=$3::jsonb,org_count,population_sha256,received_parts FROM dp_feed_health_assemblies WHERE source=$1 AND incarnation=$2")
            .bind(cursor).bind(inc).bind(&header).fetch_optional(&mut *tx).await?;
        let received = if let Some((index, ordinal, header_matches, count, digest, received)) =
            assembly
        {
            anyhow::ensure!(
                (index, ordinal) == pos
                    && header_matches
                    && count == i64::try_from(part.org_count)?
                    && digest == part.population_sha256,
                "another Health population is incomplete, or its identity changed"
            );
            received
        } else {
            anyhow::ensure!(
                part.part_index.is_none_or(|index| index == 0),
                "Health parts must begin at zero"
            );
            if let Record::Health { minute_unix_ms, .. } = &part.record.record
                && *minute_unix_ms > 0
            {
                self.dp_choose_health_owner(cursor, inc, pos, *minute_unix_ms, &mut tx)
                    .await?;
            }
            sqlx::query("INSERT INTO dp_feed_health_assemblies (source,incarnation,record_index,record_ordinal,data_plane,shard,header,org_count,population_sha256,bytes) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,octet_length($7::jsonb::text))")
                .bind(cursor).bind(inc).bind(pos.0).bind(pos.1).bind(&part.data_plane).bind(&part.source).bind(&header)
                .bind(i64::try_from(part.org_count)?).bind(&part.population_sha256).execute(&mut *tx).await?;
            0
        };
        if let Some(index) = part.part_index {
            let Record::Health { orgs, .. } = &part.record.record else {
                unreachable!()
            };
            if i64::from(index) < i64::from(received) {
                let receipt: (i64,String) = sqlx::query_as("SELECT org_count,sha256 FROM dp_feed_health_receipts WHERE source=$1 AND incarnation=$2 AND part_index=$3")
                    .bind(cursor).bind(inc).bind(i64::from(index)).fetch_one(&mut *tx).await?;
                anyhow::ensure!(
                    receipt.0 == orgs.len() as i64 && Some(&receipt.1) == part.part_sha256.as_ref(),
                    "Health part changed on retry"
                );
                return Ok(ack(stored, received as u32, false));
            }
            anyhow::ensure!(
                i64::from(index) == i64::from(received),
                "Health parts must be contiguous; next part is {received}"
            );
            // Authorize nested orgs at acceptance, under placement locks. A
            // later move cannot make an already accepted population disappear.
            let ids: Vec<i64> = orgs
                .iter()
                .filter_map(|org| crate::domains::data_plane::org_internal(&org.org_id))
                .collect();
            let live: Vec<i64> = sqlx::query_scalar("SELECT p.org_id FROM dp_orgs p LEFT JOIN dp_link_credential_aliases a ON a.alias_data_plane_id=p.data_plane_id WHERE p.org_id=ANY($1) AND p.returned_at IS NULL AND COALESCE(a.data_plane_id,p.data_plane_id)=COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id=$2),$2) ORDER BY p.org_id FOR SHARE OF p")
                .bind(&ids).bind(&part.data_plane).fetch_all(&mut *tx).await?;
            let live: std::collections::HashSet<i64> = live.into_iter().collect();
            let mut accepted = part.record.clone();
            if let Record::Health { orgs, .. } = &mut accepted.record {
                orgs.retain(|org| {
                    crate::domains::data_plane::org_internal(&org.org_id)
                        .is_some_and(|id| live.contains(&id))
                });
            }
            let body = serde_json::to_value(accepted)?;
            let report_id = format!("{}:{inc}:{}:{}:{cursor}", cursor.len(), pos.0, pos.1);
            sqlx::query("INSERT INTO dp_feed_health_receipts (source,incarnation,part_index,org_count,sha256) VALUES ($1,$2,$3,$4,$5)")
                .bind(cursor).bind(inc).bind(i64::from(index)).bind(orgs.len() as i64).bind(&part.part_sha256).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO dp_feed_health_inbox (source,incarnation,data_plane,shard,report_id,body,bytes) VALUES ($1,$2,$3,$4,$5,$6,octet_length($6::jsonb::text))")
                .bind(cursor).bind(inc).bind(&part.data_plane).bind(&part.source).bind(report_id).bind(body).execute(&mut *tx).await?;
            sqlx::query("UPDATE dp_feed_health_assemblies SET received_parts=received_parts+1 WHERE source=$1 AND incarnation=$2")
                .bind(cursor).bind(inc).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(ack(stored, (received + 1) as u32, false));
        }
        let mut digest = HealthPartsDigest::new();
        let mut rows = sqlx::query_as::<_,(i32,i64,String)>("SELECT part_index,org_count,sha256 FROM dp_feed_health_receipts WHERE source=$1 AND incarnation=$2 ORDER BY part_index")
            .bind(cursor).bind(inc).fetch(&mut *tx);
        let mut count = 0u64;
        let mut next = 0u32;
        while let Some((index, org_count, hash)) = rows.try_next().await? {
            anyhow::ensure!(index as u32 == next, "missing Health part {next}");
            let bytes: [u8; 32] = hex::decode(hash)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid Health part digest"))?;
            digest.push(next, org_count as u64, bytes);
            count += org_count as u64;
            next += 1;
        }
        drop(rows);
        anyhow::ensure!(
            count == part.org_count && digest.finish() == part.population_sha256,
            "Health population is incomplete or digest changed"
        );
        anyhow::ensure!(
            !self
                .dp_health_has_legacy_barrier(cursor, inc, pos, &mut tx)
                .await?,
            "legacy Events below this Health position still require pre-Ack processing"
        );
        if count == 0 {
            let report_id = format!("{}:{inc}:{}:{}:{cursor}", cursor.len(), pos.0, pos.1);
            sqlx::query("INSERT INTO dp_feed_health_inbox (source,incarnation,data_plane,shard,report_id,body,bytes) VALUES ($1,$2,$3,$4,$5,$6,octet_length($6::jsonb::text))")
                .bind(cursor).bind(inc).bind(&part.data_plane).bind(&part.source).bind(report_id).bind(&header).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE dp_feed_sources SET stored_index=$3,stored_ordinal=$4,updated_at=now() WHERE source=$1 AND incarnation=$2")
            .bind(cursor).bind(inc).bind(pos.0).bind(pos.1).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM dp_feed_health_assemblies WHERE source=$1 AND incarnation=$2")
            .bind(cursor)
            .bind(inc)
            .execute(&mut *tx)
            .await?;
        self.dp_health_retire_completed(cursor, inc, pos, &mut tx)
            .await?;
        tx.commit().await?;
        Ok(ack(pos, next, true))
    }

    pub async fn dp_claim_health(&self) -> anyhow::Result<Option<DpFeedHealthRecord>> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "Health worker requires transaction"
        );
        Ok(sqlx::query_as("SELECT id,source,data_plane,shard,report_id,body FROM dp_feed_health_inbox WHERE available_at<=now() ORDER BY available_at,id FOR UPDATE SKIP LOCKED LIMIT 1")
            .fetch_optional(&self.pool).await?)
    }
    pub async fn dp_complete_health(&self, id: i64) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM dp_feed_health_inbox WHERE id=$1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn dp_retry_health(&self, id: i64, error: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE dp_feed_health_inbox SET attempts=LEAST(attempts+1,1000000),last_error=$2,available_at=now()+make_interval(secs=>LEAST(60.0,power(2.0,LEAST(attempts,6)))) WHERE id=$1")
            .bind(id).bind(error.chars().take(2048).collect::<String>()).execute(&self.pool).await?;
        Ok(())
    }
    pub(super) async fn dp_choose_health_owner(
        &self,
        cursor: &str,
        inc: i64,
        pos: (i64, i64),
        at_ms: i64,
        tx: &mut crate::storage::transaction::DbTx,
    ) -> anyhow::Result<()> {
        let minute = chrono::DateTime::from_timestamp_millis(at_ms)
            .ok_or_else(|| anyhow::anyhow!("Health minute is outside timestamp range"))?;
        let minute = super::timeline_minute(minute);
        let report_id = format!("{}:{inc}:{}:{}:{cursor}", cursor.len(), pos.0, pos.1);
        sqlx::query("INSERT INTO monitoring_shard_report_owners(shard,minute,report_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(cursor).bind(minute).bind(report_id).execute(&mut **tx).await?;
        Ok(())
    }
    async fn dp_health_has_legacy_barrier(
        &self,
        cursor: &str,
        inc: i64,
        pos: (i64, i64),
        tx: &mut crate::storage::transaction::DbTx,
    ) -> anyhow::Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dp_feed_inbox WHERE source=$1 AND incarnation=$2 AND ack_blocking AND NOT completed AND (record_index,record_ordinal)<=($3,$4))")
            .bind(cursor).bind(inc).bind(pos.0).bind(pos.1).fetch_one(&mut **tx).await?)
    }
    async fn dp_health_retire_completed(
        &self,
        cursor: &str,
        inc: i64,
        pos: (i64, i64),
        tx: &mut crate::storage::transaction::DbTx,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM dp_feed_inbox WHERE source=$1 AND incarnation=$2 AND completed AND (record_index,record_ordinal)<=($3,$4)")
            .bind(cursor).bind(inc).bind(pos.0).bind(pos.1).execute(&mut **tx).await?;
        Ok(())
    }
}
