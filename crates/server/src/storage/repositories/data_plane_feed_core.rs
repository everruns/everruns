//! Logical core receipts and organization-placement fencing for durable custody.
use super::Database;

impl Database {
    /// Must precede the lane lock in the core transaction. Use an exclusive
    /// fence because monetary processing also updates feed_cost_micros: a
    /// stale claimant must not hold SHARE while waiting for the winning lane.
    /// Return-to-v1 cannot straddle projection creation and inbox removal.
    pub async fn dp_lock_feed_org(&self, org: i64, data_plane: &str) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed org fence requires transaction"
        );
        Ok(sqlx::query_scalar::<_, i64>("SELECT p.org_id FROM dp_orgs p LEFT JOIN dp_link_credential_aliases a ON a.alias_data_plane_id = p.data_plane_id WHERE p.org_id = $1 AND p.returned_at IS NULL AND COALESCE(a.data_plane_id, p.data_plane_id) = COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2) FOR UPDATE OF p")
            .bind(org).bind(data_plane).fetch_optional(&self.pool).await?.is_some())
    }

    /// Hold through a mutable mirror write. Soft deletion updates this same
    /// session row, so a delayed record observes the committed tombstone or
    /// finishes before deletion can commit. Unscoped lookup distinguishes
    /// a foreign/deleted row (skip) from a missing dependency (retry).
    pub async fn dp_lock_session_mirror(
        &self,
        session: everruns_contracts::typed_id::SessionId,
    ) -> anyhow::Result<Option<(i64, bool)>> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "mutable feed mirror requires transaction"
        );
        Ok(sqlx::query_as(
            "SELECT org_id, deleted_at IS NOT NULL FROM sessions WHERE id = $1 FOR SHARE",
        )
        .bind(session)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// A copied opaque branch has no ordering relation to an archived branch.
    /// Only a current-fleet proof can authorize replacing the latest projection;
    /// hold that floor and the live session through the enclosing core commit.
    pub async fn dp_upsert_session_summary_at_branch(
        &self,
        s: super::data_plane::DpSessionSummary<'_>,
        branch: Option<u64>,
    ) -> anyhow::Result<bool> {
        let Some(branch) = branch else {
            return self.dp_upsert_session_summary_if_new(s).await;
        };
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "branch summary requires transaction"
        );
        let id = s
            .session_id
            .parse::<everruns_contracts::typed_id::SessionId>()?;
        match self.dp_lock_session_mirror(id).await? {
            Some((org, false)) if org == s.org_id => {}
            Some(_) => return Ok(false),
            None => anyhow::bail!("branch summary awaits its session"),
        }
        let proof: Option<(Option<serde_json::Value>, Option<String>, String)> = sqlx::query_as(
            "SELECT authority,proof_boot,pg_postmaster_start_time()::text || '/' || current_database() || '/' || (SELECT oid::text FROM pg_database WHERE datname=current_database()) FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2 FOR SHARE")
            .bind(s.org_id).bind(id).fetch_optional(&self.pool).await?;
        let Some((Some(authority), proof_boot, live_boot)) = proof else {
            anyhow::bail!("branch summary awaits current fleet authorization");
        };
        anyhow::ensure!(
            proof_boot.as_deref() == Some(live_boot.as_str()),
            "branch summary authority belongs to a prior database boot"
        );
        if authority["history_branch"].as_u64() != Some(branch) {
            return Ok(false);
        }
        let changed=sqlx::query(
            "INSERT INTO dp_session_summaries (session_id,org_id,data_plane_id,agent_id,session_version,title,status,turns,cost_micros,created_at,last_activity_at,history_branch)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12::text::numeric)
             ON CONFLICT(session_id) DO UPDATE SET data_plane_id=excluded.data_plane_id,agent_id=excluded.agent_id,session_version=excluded.session_version,title=excluded.title,status=excluded.status,turns=excluded.turns,cost_micros=excluded.cost_micros,last_activity_at=excluded.last_activity_at,history_branch=excluded.history_branch,updated_at=now()
             WHERE dp_session_summaries.org_id=excluded.org_id AND (dp_session_summaries.history_branch IS DISTINCT FROM excluded.history_branch OR dp_session_summaries.session_version<excluded.session_version)")
            .bind(s.session_id).bind(s.org_id).bind(s.data_plane_id).bind(s.agent_id).bind(s.session_version).bind(s.title).bind(s.status).bind(s.turns).bind(s.cost_micros).bind(s.created_at).bind(s.last_activity_at).bind(branch.to_string()).execute(&self.pool).await?;
        Ok(changed.rows_affected() != 0)
    }

    /// Caller holds the accepted summary's floor and session locks. A proven
    /// restore may replace an archived future timestamp; clocks cannot veto it.
    pub async fn dp_apply_branch_session_summary(
        &self,
        org: i64,
        session: everruns_contracts::typed_id::SessionId,
        outcome: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "branch summary requires transaction"
        );
        sqlx::query("UPDATE sessions SET status='idle',last_turn_status=NULLIF($3,''),last_turn_at=CASE WHEN $3='' THEN NULL ELSE $4 END,updated_at=now() WHERE org_id=$1 AND id=$2 AND deleted_at IS NULL")
            .bind(org).bind(session).bind(outcome).bind(at).execute(&self.pool).await?;
        Ok(())
    }

    /// The latest summary projection and one logical outcome are separate
    /// facts: v2 may first arrive after v3, including from a restored source.
    /// Do not insert a receipt that could reserve another org's session id.
    pub async fn dp_note_feed_summary(
        &self,
        org: i64,
        session: &str,
        history_branch: Option<u64>,
        version: i64,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed summary receipt requires transaction"
        );
        // A pending authorized projection must not silently acknowledge an
        // outcome whose CP-created summary dependency is not present yet.
        let owner = self.dp_session_org(session).await?;
        anyhow::ensure!(
            owner.is_some(),
            "summary counter awaits its session projection"
        );
        if owner != Some(org) {
            return Ok(false);
        }
        let result = sqlx::query("WITH owner AS (SELECT session_id FROM dp_session_summaries WHERE org_id = $1 AND session_id = $2 FOR SHARE) INSERT INTO dp_feed_session_counter_receipts (org_id, session_id, history_branch, session_version) SELECT $1, session_id, $3::text::numeric, $4 FROM owner ON CONFLICT DO NOTHING")
            .bind(org).bind(session).bind(history_branch.unwrap_or(0).to_string()).bind(version).execute(&self.pool).await?;
        Ok(result.rows_affected() != 0)
    }
}
