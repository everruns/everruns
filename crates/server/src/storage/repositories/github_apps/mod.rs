// PostgreSQL repository: per-agent GitHub Apps (migrations 149 and 153)

pub(super) mod rows;
use rows::*;

use super::Database;
use crate::kernel_imports::contracts::typed_id::ActorId;
use anyhow::Result;
use uuid::Uuid;

const COLUMNS: &str = "id, org_id, actor_id, app_id, slug, name, html_url, owner_login, client_id, client_secret_encrypted, private_key_encrypted, webhook_secret_encrypted, created_by_user_id, created_at, updated_at";

impl Database {
    pub async fn create_github_app(&self, input: CreateGitHubAppRow) -> Result<GitHubAppRow> {
        let sql = format!(
            "INSERT INTO github_apps (id, org_id, actor_id, app_id, slug, name, html_url, owner_login, client_id, client_secret_encrypted, private_key_encrypted, webhook_secret_encrypted, created_by_user_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
             RETURNING {COLUMNS}"
        );
        Ok(
            sqlx::query_as::<_, GitHubAppRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(input.id)
                .bind(input.org_id)
                .bind(input.actor_id)
                .bind(input.app_id)
                .bind(&input.slug)
                .bind(&input.name)
                .bind(&input.html_url)
                .bind(&input.owner_login)
                .bind(&input.client_id)
                .bind(&input.client_secret_encrypted)
                .bind(&input.private_key_encrypted)
                .bind(&input.webhook_secret_encrypted)
                .bind(input.created_by_user_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// Look an App up by its row id alone. Used by unauthenticated GitHub
    /// callbacks (webhook, setup) whose URL carries the id; callers must then
    /// authenticate the request against the row's secrets or org.
    pub async fn get_github_app_unscoped(&self, id: Uuid) -> Result<Option<GitHubAppRow>> {
        let sql = format!("SELECT {COLUMNS} FROM github_apps WHERE id = $1");
        Ok(
            sqlx::query_as::<_, GitHubAppRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn get_github_app_for_identity(
        &self,
        org_id: i64,
        actor_id: ActorId,
    ) -> Result<Option<GitHubAppRow>> {
        let sql = format!("SELECT {COLUMNS} FROM github_apps WHERE org_id = $1 AND actor_id = $2");
        Ok(
            sqlx::query_as::<_, GitHubAppRow>(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(org_id)
                .bind(actor_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// GitHub accounts this org already knows, for suggesting where a new App
    /// should live: installation accounts of the org's `github` connections
    /// (per-agent Apps and the shared deployment App alike) and the owners of
    /// its Apps. Stored data only, scoped to `org_id` through the connection's
    /// actor. Not deduplicated; callers fold case.
    pub async fn list_known_github_accounts(
        &self,
        org_id: i64,
    ) -> Result<Vec<KnownGitHubAccountRow>> {
        Ok(sqlx::query_as::<_, KnownGitHubAccountRow>(
            "SELECT login, account_type FROM (
                 SELECT c.provider_username AS login,
                        c.provider_metadata->>'account_type' AS account_type
                   FROM actor_connections c
                   JOIN actors v ON v.id = c.actor_id
                  WHERE v.org_id = $1
                    AND v.status <> 'deleted'
                    AND c.provider = 'github'
                    AND c.installation_id IS NOT NULL
                    AND c.provider_username IS NOT NULL
                    AND btrim(c.provider_username) <> ''
                 UNION ALL
                 SELECT owner_login AS login, NULL AS account_type
                   FROM github_apps
                  WHERE org_id = $1
                    AND owner_login IS NOT NULL
                    AND btrim(owner_login) <> ''
             ) known
             LIMIT 500",
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_github_app(&self, id: Uuid) -> Result<bool> {
        let result = sqlx::query("DELETE FROM github_apps WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// An agent's GitHub behaviour as a helper: `inherit` (the default, also
    /// when no row exists) or `own`. See migration agent_github_settings.
    pub async fn agent_github_as_helper(&self, org_id: i64, agent_id: Uuid) -> Result<String> {
        let mode: Option<String> = sqlx::query_scalar(
            "SELECT as_helper FROM agent_github_settings WHERE org_id = $1 AND agent_id = $2",
        )
        .bind(org_id)
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(mode.unwrap_or_else(|| "inherit".to_string()))
    }

    pub async fn set_agent_github_as_helper(
        &self,
        org_id: i64,
        agent_id: Uuid,
        mode: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO agent_github_settings (agent_id, org_id, as_helper)
             SELECT id, org_id, $3 FROM agents WHERE id = $2 AND org_id = $1
             ON CONFLICT (agent_id) DO UPDATE
                 SET as_helper = EXCLUDED.as_helper, updated_at = now()",
        )
        .bind(org_id)
        .bind(agent_id)
        .bind(mode)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
