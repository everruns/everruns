//! Adoption metadata stays separate from executable agent configuration and source sync.
use super::Database;
use anyhow::Result;
use serde_json::Value;
use uuid::Uuid;

impl Database {
    pub async fn get_agent_package_setup(&self, org: i64, agent: Uuid) -> Result<Option<Value>> {
        Ok(sqlx::query_scalar::<_, Value>("SELECT jsonb_build_object('template', template, 'answers', answers, 'provenance', provenance, 'revision', revision, 'completed', completed, 'started', started) FROM agent_package_setups WHERE org_id=$1 AND agent_id=$2")
            .bind(org).bind(agent).fetch_optional(&self.pool).await?)
    }

    pub async fn create_agent_package_setup(
        &self,
        org: i64,
        agent: Uuid,
        template: &Value,
        provenance: &Value,
        digest: &str,
    ) -> Result<()> {
        sqlx::query("INSERT INTO agent_package_setups(org_id, agent_id, template, provenance, template_digest) VALUES($1,$2,$3,$4,$5)")
            .bind(org).bind(agent).bind(template).bind(provenance).bind(digest).execute(&self.pool).await?;
        Ok(())
    }

    /// Serialize the first import as well as retries before a shell exists.
    pub async fn pending_agent_package_setup(
        &self,
        org: i64,
        digest: &str,
    ) -> Result<Option<Uuid>> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,$2))")
            .bind(digest)
            .bind(org)
            .execute(&self.pool)
            .await?;
        sqlx::query("UPDATE agent_package_setups s SET resume_candidate=FALSE FROM agents a WHERE s.agent_id=a.id AND s.org_id=$1 AND s.template_digest=$2 AND a.status <> 'active'").bind(org).bind(digest).execute(&self.pool).await?;
        Ok(sqlx::query_scalar("SELECT agent_id FROM agent_package_setups WHERE org_id=$1 AND template_digest=$2 AND NOT completed AND resume_candidate")
            .bind(org).bind(digest).fetch_optional(&self.pool).await?)
    }

    pub async fn save_agent_package_setup(
        &self,
        org: i64,
        agent: Uuid,
        revision: i64,
        answers: &Value,
        completed: bool,
    ) -> Result<bool> {
        Ok(sqlx::query("UPDATE agent_package_setups SET answers=$4, completed=$5, revision=revision+1, updated_at=NOW() WHERE org_id=$1 AND agent_id=$2 AND revision=$3 AND NOT completed")
            .bind(org).bind(agent).bind(revision).bind(answers).bind(completed).execute(&self.pool).await?.rows_affected()==1)
    }

    pub async fn agent_package_setup_provenance(
        &self,
        org: i64,
        agent: Uuid,
        provenance: &Value,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE agent_package_setups SET provenance=$3 WHERE org_id=$1 AND agent_id=$2",
        )
        .bind(org)
        .bind(agent)
        .bind(provenance)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn start_agent_package_setup(
        &self,
        org: i64,
        agent: Uuid,
        revision: i64,
    ) -> Result<bool> {
        Ok(sqlx::query("UPDATE agent_package_setups SET started=TRUE, revision=revision+1, updated_at=NOW() WHERE org_id=$1 AND agent_id=$2 AND revision=$3 AND completed AND NOT started")
            .bind(org).bind(agent).bind(revision).execute(&self.pool).await?.rows_affected()==1)
    }
}
