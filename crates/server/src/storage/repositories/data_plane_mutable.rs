//! Per-session causal floor and per-key tombstones commit with mutable mirrors.
use super::Database;
use everruns_contracts::dataplane::MutableStamp;
use everruns_contracts::typed_id::SessionId;
use serde_json::Value;

type Receipt = (String, Value, Value, Value);
impl Database {
    async fn dp_mutable_floor(
        &self,
        org: i64,
        session: SessionId,
    ) -> anyhow::Result<(u64, Option<Value>)> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "mutable projection requires transaction"
        );
        anyhow::ensure!(
            self.dp_lock_session_mirror(session).await? == Some((org, false)),
            "mutable receipt requires its same-org live session"
        );
        sqlx::query(
            "INSERT INTO dp_mutable_floors(org_id,session_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(org)
        .bind(session)
        .execute(&self.pool)
        .await?;
        let (revision,stamp):(String,Option<Value>)=sqlx::query_as("SELECT revision::text,stamp FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2 FOR UPDATE")
            .bind(org).bind(session).fetch_one(&self.pool).await?;
        Ok((revision.parse()?, stamp))
    }
    /// The caller has locked/rechecked same-org live session ownership first.
    /// A floor makes all older and unstamped records obsolete, including keys
    /// that were never seen before this CP restore/incarnation.
    pub async fn dp_accept_mutable(
        &self,
        org: i64,
        session: SessionId,
        kind: &str,
        key: &Value,
        stamp: Option<MutableStamp>,
        payload: &Value,
    ) -> anyhow::Result<bool> {
        let (floor, floor_stamp) = self.dp_mutable_floor(org, session).await?;
        if !self.dp_mutable_branch_allowed(org, session, stamp).await? {
            return Ok(false);
        }
        let key_hash = everruns_core::session_commands::fingerprint_digest(key).to_string();
        let Some(stamp) = stamp else {
            if floor > 0 {
                return Ok(false);
            }
            let modern:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2 AND kind=$3 AND key_hash=$4)")
                .bind(org).bind(session).bind(kind).bind(&key_hash).fetch_one(&self.pool).await?;
            return Ok(!modern);
        };
        anyhow::ensure!(stamp.revision > 0, "mutable revision must be positive");
        if stamp.revision < floor {
            return Ok(false);
        }
        let stamp = serde_json::to_value(stamp)?;
        if stamp["revision"].as_u64() == Some(floor) {
            anyhow::ensure!(
                floor_stamp.as_ref() == Some(&stamp),
                "mutable item conflicts with its baseline authority"
            );
        }
        let revision = stamp["revision"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("invalid mutable revision"))?;
        let digest = everruns_core::session_commands::fingerprint_digest(payload);
        let inconsistent:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2 AND revision=$3::text::numeric AND stamp<>$4)")
            .bind(org).bind(session).bind(revision.to_string()).bind(&stamp).fetch_one(&self.pool).await?;
        anyhow::ensure!(
            !inconsistent,
            "conflicting causal authority at identical mutable revision"
        );
        let old:Option<Receipt>=sqlx::query_as("SELECT revision::text,stamp,key_data,digest FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2 AND kind=$3 AND key_hash=$4")
            .bind(org).bind(session).bind(kind).bind(&key_hash).fetch_optional(&self.pool).await?;
        if let Some((prior, prior_stamp, prior_key, prior_digest)) = old {
            anyhow::ensure!(prior_key == *key, "mutable key digest collision");
            let prior: u64 = prior.parse()?;
            if prior > revision {
                return Ok(false);
            }
            if prior == revision {
                anyhow::ensure!(
                    prior_stamp == stamp && prior_key == *key && prior_digest == digest,
                    "conflicting mutable payload at identical revision; retain for investigation"
                );
                return Ok(false);
            }
        } else {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2",
            )
            .bind(org)
            .bind(session)
            .fetch_one(&self.pool)
            .await?;
            anyhow::ensure!(
                count < 4096,
                "mutable projection receipt capacity exhausted; send a fresh baseline"
            );
        }
        sqlx::query("INSERT INTO dp_mutable_receipts(org_id,session_id,kind,key_hash,key_data,revision,stamp,digest) VALUES($1,$2,$3,$4,$5,$6::text::numeric,$7,$8) ON CONFLICT(org_id,session_id,kind,key_hash) DO UPDATE SET key_data=excluded.key_data,revision=excluded.revision,stamp=excluded.stamp,digest=excluded.digest")
            .bind(org).bind(session).bind(kind).bind(&key_hash).bind(key).bind(revision.to_string()).bind(stamp).bind(digest).execute(&self.pool).await?;
        Ok(true)
    }
    /// Reset and snapshot items commute: equal/newer item receipts survive,
    /// while old CP-only keys are released and their future replay is fenced.
    pub async fn dp_reset_mutable(
        &self,
        org: i64,
        session: SessionId,
        stamp: MutableStamp,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            stamp.revision > 0,
            "mutable reset revision must be positive"
        );
        let (floor, prior) = self.dp_mutable_floor(org, session).await?;
        if !self
            .dp_mutable_branch_allowed(org, session, Some(stamp))
            .await?
        {
            return Ok(());
        }
        if floor > stamp.revision {
            return Ok(());
        }
        let value = serde_json::to_value(stamp)?;
        if floor == stamp.revision {
            anyhow::ensure!(
                prior.as_ref() == Some(&value),
                "conflicting mutable reset at identical revision"
            );
            return Ok(());
        }
        let revision = stamp.revision.to_string();
        let conflicting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2 AND revision=$3::text::numeric AND stamp<>$4)")
            .bind(org).bind(session).bind(&revision).bind(&value).fetch_one(&self.pool).await?;
        anyhow::ensure!(
            !conflicting,
            "mutable reset conflicts with already received baseline items"
        );
        sqlx::query("UPDATE session_resources resource SET status='released' WHERE resource.session_id=$2 AND NOT EXISTS(SELECT 1 FROM dp_mutable_receipts receipt WHERE receipt.org_id=$1 AND receipt.session_id=$2 AND receipt.kind='resource' AND receipt.key_data=to_jsonb(resource.resource_id) AND receipt.revision >= $3::text::numeric)")
            .bind(org).bind(session).bind(&revision).execute(&self.pool).await?;
        sqlx::query("UPDATE leased_resources lease SET status='released',cleanup_started_at=NULL,cleanup_completed_at=now(),lease_expires_at=now(),last_cleanup_error=NULL,updated_at=now() WHERE lease.org_id=$1 AND lease.session_id=$2 AND lease.metadata->>'swept_by'='data_plane' AND NOT EXISTS(SELECT 1 FROM dp_mutable_receipts receipt WHERE receipt.org_id=$1 AND receipt.session_id=$2 AND receipt.kind='lease' AND receipt.key_data=jsonb_build_array(lease.provider,lease.resource_type,lease.external_id) AND receipt.revision >= $3::text::numeric)")
            .bind(org).bind(session).bind(&revision).execute(&self.pool).await?;
        sqlx::query("UPDATE dp_mutable_floors SET revision=$3::text::numeric,stamp=$4 WHERE org_id=$1 AND session_id=$2")
            .bind(org).bind(session).bind(&revision).bind(value).execute(&self.pool).await?;
        sqlx::query("DELETE FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2 AND revision < $3::text::numeric")
            .bind(org).bind(session).bind(&revision).execute(&self.pool).await?;
        Ok(())
    }
}

impl Database {
    /// This live server tag is not restored from application tables. It is
    /// compared only by equality, never as a source mutation timestamp.
    pub async fn dp_mutable_proof_boot(&self) -> anyhow::Result<String> {
        Ok(
            sqlx::query_scalar("SELECT pg_postmaster_start_time()::text || '/' || current_database() || '/' || (SELECT oid::text FROM pg_database WHERE datname=current_database())")
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// No org or monetary transaction is held by callers of these methods.
    pub async fn dp_mutable_authority(
        &self,
        org: i64,
        session: SessionId,
    ) -> anyhow::Result<Option<(Value, Option<String>)>> {
        Ok(sqlx::query_as("SELECT authority,proof_boot FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2 AND authority IS NOT NULL")
            .bind(org).bind(session).fetch_optional(&self.pool).await?)
    }
    pub async fn dp_begin_mutable_reconcile(
        &self,
        org: i64,
        session: SessionId,
        ticket: &str,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            !crate::storage::transaction::in_transaction(),
            "mutable probe must run outside org transaction"
        );
        anyhow::ensure!(
            self.get_session_organization_id(session).await? == Some(org),
            "mutable session projection is missing or foreign"
        );
        sqlx::query(
            "INSERT INTO dp_mutable_floors(org_id,session_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(org)
        .bind(session)
        .execute(&self.pool)
        .await?;
        Ok(sqlx::query("UPDATE dp_mutable_floors SET reconcile_ticket=$3,reconcile_until=now()+interval '20 seconds' WHERE org_id=$1 AND session_id=$2 AND (reconcile_until IS NULL OR reconcile_until<=now())")
            .bind(org).bind(session).bind(ticket).execute(&self.pool).await?.rows_affected()==1)
    }
    /// Fenced commit: a slow probe cannot replace a later worker's authority.
    pub async fn dp_commit_mutable_authority(
        &self,
        org: i64,
        session: SessionId,
        ticket: &str,
        boot: &str,
        plane: &str,
        authority: &Value,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "mutable authority commit requires transaction"
        );
        let row:Option<(Option<Value>,)>=sqlx::query_as("SELECT authority FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2 AND reconcile_ticket=$3 AND reconcile_until>now() AND EXISTS(SELECT 1 FROM dp_orgs placement WHERE placement.org_id=$1 AND placement.returned_at IS NULL AND placement.data_plane_id=$4) FOR UPDATE")
            .bind(org).bind(session).bind(ticket).bind(plane).fetch_optional(&self.pool).await?;
        let Some((old,)) = row else {
            return Ok(false);
        };
        if old.as_ref().and_then(|value| value.get("history_branch"))
            != authority.get("history_branch")
        {
            sqlx::query("DELETE FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2")
                .bind(org)
                .bind(session)
                .execute(&self.pool)
                .await?;
            sqlx::query("UPDATE dp_mutable_floors SET revision=0,stamp=NULL WHERE org_id=$1 AND session_id=$2")
                .bind(org).bind(session).execute(&self.pool).await?;
        }
        sqlx::query("UPDATE dp_mutable_floors SET authority=$4,proof_boot=$5 WHERE org_id=$1 AND session_id=$2 AND reconcile_ticket=$3")
            .bind(org).bind(session).bind(ticket).bind(authority).bind(boot).execute(&self.pool).await?;
        Ok(true)
    }
    pub async fn dp_finish_mutable_reconcile(
        &self,
        org: i64,
        session: SessionId,
        ticket: &str,
    ) -> anyhow::Result<()> {
        sqlx::query("UPDATE dp_mutable_floors SET reconcile_ticket=NULL,reconcile_until=NULL WHERE org_id=$1 AND session_id=$2 AND reconcile_ticket=$3")
            .bind(org).bind(session).bind(ticket).execute(&self.pool).await?;
        Ok(())
    }
    async fn dp_mutable_branch_allowed(
        &self,
        org: i64,
        session: SessionId,
        stamp: Option<MutableStamp>,
    ) -> anyhow::Result<bool> {
        // Recheck on the transaction's actual connection: a database restart
        // between preflight and this lock must not make an old proof valid.
        let row:Option<(Option<Value>,Option<String>,String)>=sqlx::query_as(
            "SELECT authority,proof_boot,pg_postmaster_start_time()::text || '/' || current_database() || '/' || (SELECT oid::text FROM pg_database WHERE datname=current_database()) FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2")
            .bind(org).bind(session).fetch_optional(&self.pool).await?;
        if let Some((Some(_), proof, live)) = &row {
            anyhow::ensure!(
                proof.as_deref() == Some(live.as_str()),
                "mutable authority proof belongs to a prior database boot; reconcile outside core locks"
            );
        }
        match (row.and_then(|row| row.0), stamp) {
            (Some(authority), Some(stamp)) => {
                Ok(authority["history_branch"].as_u64() == Some(stamp.history_branch))
            }
            (Some(_), None) => Ok(false),
            (None, Some(_)) => anyhow::bail!("mutable branch lacks current fleet authorization"),
            (None, None) => Ok(true),
        }
    }
}
