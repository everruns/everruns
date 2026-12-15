//! Private link material is encrypted; lookup hashes and signing JWKS are public metadata.

use super::Database;
use anyhow::Result;
use serde_json::Value;

/// The planes the environment link may bootstrap: those holding a live
/// placement, or every registered plane while none does.
///
/// Decision (prod 2026-12-08): a live rename keeps the former `data_planes`
/// row (records are never purged), so counting every row made the renamed
/// hosted plane look ambiguous and would have refused its environment link,
/// session tokens and feed cursor on upgrade. A plane without placements
/// cannot take any through the environment link (`enable_org` resolves
/// `link_for` first), so leaving it out grants it nothing.
// A macro so each query stays one `&'static str` (sqlx refuses built SQL).
macro_rules! bootstrap_planes {
    () => {
        "SELECT data_plane_id FROM (
        SELECT DISTINCT data_plane_id FROM dp_orgs WHERE returned_at IS NULL
        UNION
        SELECT data_plane_id FROM data_planes
         WHERE NOT EXISTS (SELECT 1 FROM dp_orgs WHERE returned_at IS NULL)
    ) bootstrap ORDER BY data_plane_id LIMIT 2"
    };
}

/// The caller holds the data-plane row locks and has created the target row.
pub(super) async fn rename_link_credentials(
    tx: &mut sqlx::PgConnection,
    from: &str,
    to: &str,
) -> Result<()> {
    async fn owner(tx: &mut sqlx::PgConnection, name: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT data_plane_id FROM dp_link_credentials WHERE data_plane_id =
            COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $1), $1)")
            .bind(name).fetch_optional(&mut *tx).await?)
    }
    let source = owner(tx, from).await?;
    let target = owner(tx, to).await?;
    anyhow::ensure!(
        target
            .as_ref()
            .is_none_or(|target| source.as_ref() == Some(target)),
        "the target data plane already has different credentials"
    );
    sqlx::query("UPDATE dp_link_feed_owners SET data_plane_id = $2 WHERE data_plane_id = $1")
        .bind(from)
        .bind(to)
        .execute(&mut *tx)
        .await?;
    let Some(source) = source else {
        return Ok(());
    };
    if source != from {
        anyhow::ensure!(
            source == to,
            "rename the canonical data-plane id instead of an alias"
        );
        return Ok(()); // Repeat the rename to catch reports under the old id.
    }
    // Renaming back to an old alias must not create a self-alias through
    // the cascading FK. Other old labels follow the canonical owner.
    sqlx::query("DELETE FROM dp_link_credential_aliases WHERE alias_data_plane_id = $1 AND data_plane_id = $2")
        .bind(to).bind(from).execute(&mut *tx).await?;
    sqlx::query("UPDATE dp_link_credentials SET data_plane_id = $2, updated_at = now() WHERE data_plane_id = $1")
        .bind(from).bind(to).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO dp_link_credential_aliases (alias_data_plane_id, data_plane_id) VALUES ($1, $2)")
        .bind(from).bind(to).execute(&mut *tx).await?;
    Ok(())
}
#[derive(Clone, sqlx::FromRow)]
pub struct DpLinkCredentialsRow {
    pub data_plane_id: String,
    pub wrapping_key_encrypted: Vec<u8>,
    pub token_encrypted: Vec<u8>,
    pub token_sha256: Vec<u8>,
    pub signing_key_id: String,
    pub signing_jwks: Value,
}

impl Database {
    /// Give each authenticated plane a separate cursor namespace; preserve
    /// existing single-plane positions and retain identity through renames.
    pub async fn dp_feed_cursor(&self, source: &str, plane: &str) -> Result<String> {
        let mut tx = self.pool.begin().await?;
        // Renames lock this row exclusively. Resolve aliases in the next
        // statement so a rename that finished while we waited is visible.
        sqlx::query("SELECT data_plane_id FROM data_planes WHERE data_plane_id = $1 FOR KEY SHARE")
            .bind(plane)
            .fetch_one(&mut *tx)
            .await?;
        let cursor = sqlx::query_scalar(concat!("INSERT INTO dp_link_feed_owners (source, data_plane_id, cursor_source)
            SELECT $1, COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2),
                CASE WHEN ARRAY(", bootstrap_planes!(), ") =
                        ARRAY[COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2)]
                    AND EXISTS (SELECT 1 FROM dp_feed_sources WHERE source = $1)
                    THEN $1 ELSE 'dp-feed-' || gen_random_uuid()::text END
            ON CONFLICT (data_plane_id, source) DO UPDATE SET source = EXCLUDED.source
            RETURNING cursor_source"))
            .bind(source).bind(plane).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(cursor)
    }

    /// One bulk ownership lookup; renamed labels resolve to their canonical plane.
    pub async fn dp_live_org_ids_for_plane(
        &self,
        ids: &[i64],
        plane: &str,
    ) -> Result<std::collections::HashSet<i64>> {
        if ids.is_empty() {
            return Ok(Default::default());
        }
        let found: Vec<i64> = sqlx::query_scalar("SELECT p.org_id FROM dp_orgs p
            LEFT JOIN dp_link_credential_aliases a ON a.alias_data_plane_id = p.data_plane_id
            WHERE p.org_id = ANY($1) AND p.returned_at IS NULL AND COALESCE(a.data_plane_id, p.data_plane_id) =
            COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2)")
            .bind(ids).bind(plane).fetch_all(&self.pool).await?;
        Ok(found.into_iter().collect())
    }

    pub async fn dp_put_link_credentials(&self, row: &DpLinkCredentialsRow) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT data_plane_id FROM data_planes WHERE data_plane_id = $1 FOR UPDATE")
            .bind(&row.data_plane_id)
            .fetch_one(&mut *tx)
            .await?;
        let alias: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM dp_link_credential_aliases WHERE alias_data_plane_id = $1)")
            .bind(&row.data_plane_id).fetch_one(&mut *tx).await?;
        anyhow::ensure!(
            !alias,
            "a data-plane alias cannot receive independent credentials"
        );
        sqlx::query("INSERT INTO dp_link_credentials
            (data_plane_id, wrapping_key_encrypted, token_encrypted, token_sha256, signing_key_id, signing_jwks)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (data_plane_id) DO UPDATE SET
                wrapping_key_encrypted = EXCLUDED.wrapping_key_encrypted,
                token_encrypted = EXCLUDED.token_encrypted,
                token_sha256 = EXCLUDED.token_sha256,
                signing_key_id = EXCLUDED.signing_key_id,
                signing_jwks = EXCLUDED.signing_jwks, updated_at = now()")
            .bind(&row.data_plane_id).bind(&row.wrapping_key_encrypted)
            .bind(&row.token_encrypted).bind(&row.token_sha256)
            .bind(&row.signing_key_id).bind(&row.signing_jwks)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn dp_link_credentials(&self, id: &str) -> Result<Option<DpLinkCredentialsRow>> {
        Ok(sqlx::query_as("SELECT data_plane_id, wrapping_key_encrypted, token_encrypted,
            token_sha256, signing_key_id, signing_jwks FROM dp_link_credentials WHERE data_plane_id =
            COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $1), $1)")
            .bind(id).fetch_optional(&self.pool).await?)
    }

    pub async fn dp_link_token_owner(&self, hash: &[u8]) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT data_plane_id FROM dp_link_credentials WHERE token_sha256 = $1",
        )
        .bind(hash)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn dp_link_signing_key_owner(&self, kid: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT data_plane_id FROM dp_link_credentials WHERE signing_key_id = $1",
        )
        .bind(kid)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn dp_has_link_credentials(&self) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM dp_link_credentials)")
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// At most two of `bootstrap_planes!`: one means the environment link
    /// is unambiguous.
    pub async fn dp_link_plane_ids(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(bootstrap_planes!())
            .fetch_all(&self.pool)
            .await?)
    }
}
