// PostgreSQL repository: Harnesses (base configuration for sessions), Harness Capabilities

mod fold;
pub(super) mod rows;
use rows::*;

use super::Database;
use super::build_search_sql;
use anyhow::Result;
use everruns_contracts::typed_id::HarnessId;
use everruns_server_macros::sql;
use std::collections::HashMap;
use uuid::Uuid;

impl Database {
    /// Move everything bound to a retired built-in harness onto its
    /// replacement, writing `carried` (the capabilities the replacement lacks
    /// or configures differently) into each moved agent and custom child.
    ///
    /// An agent's own entry for a capability wins over a carried one. Agents
    /// that followed the organization default are pinned first when that
    /// default is the retired harness, and the default moves to
    /// `default_replacement`. The retired row is archived, never deleted. One
    /// transaction; rerunning it finds nothing left to move.
    pub async fn retire_built_in_harness(
        &self,
        org_id: i64,
        retired: HarnessId,
        replacement: HarnessId,
        default_replacement: HarnessId,
        carried: &[(String, serde_json::Value)],
    ) -> Result<()> {
        let (o, r, w) = (org_id, retired.uuid(), replacement.uuid());
        let d = default_replacement.uuid();
        let ids: Vec<String> = carried.iter().map(|(id, _)| id.clone()).collect();
        let configs: Vec<serde_json::Value> =
            carried.iter().map(|(_, config)| config.clone()).collect();
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE agents SET harness_id = $2, harness_source = 'explicit', updated_at = NOW() \
             WHERE org_id = $1 AND harness_source = 'organization_default' \
             AND EXISTS (SELECT 1 FROM organization_settings s WHERE s.org_id = $1 AND s.default_harness_id = $2)")
            .bind(o).bind(r).execute(&mut *tx).await?;
        let agents: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM agents WHERE org_id = $1 AND harness_id = $2")
                .bind(o)
                .bind(r)
                .fetch_all(&mut *tx)
                .await?;
        let children: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM harnesses WHERE org_id = $1 AND parent_harness_id = $2 AND NOT is_built_in",
        )
        .bind(o).bind(r).fetch_all(&mut *tx).await?;
        if !carried.is_empty() {
            sqlx::query("INSERT INTO agent_capabilities (agent_id, capability_id, \"position\", config) \
                 SELECT a.id, d.capability_id, COALESCE((SELECT MAX(c.\"position\") FROM agent_capabilities c WHERE c.agent_id = a.id), -1) + d.ord::int, d.config \
                 FROM unnest($1::uuid[]) AS a(id) CROSS JOIN unnest($2::text[], $3::jsonb[]) WITH ORDINALITY AS d(capability_id, config, ord) \
                 ON CONFLICT (agent_id, capability_id) DO NOTHING")
                .bind(&agents).bind(&ids).bind(&configs).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO harness_capabilities (harness_id, capability_id, \"position\", config) \
                 SELECT h.id, d.capability_id, COALESCE((SELECT MAX(c.\"position\") FROM harness_capabilities c WHERE c.harness_id = h.id), -1) + d.ord::int, d.config \
                 FROM unnest($1::uuid[]) AS h(id) CROSS JOIN unnest($2::text[], $3::jsonb[]) WITH ORDINALITY AS d(capability_id, config, ord) \
                 ON CONFLICT (harness_id, capability_id) DO NOTHING")
                .bind(&children).bind(&ids).bind(&configs).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE agents SET harness_id = $3, updated_at = NOW() WHERE org_id = $1 AND harness_id = $2")
            .bind(o).bind(r).bind(w).execute(&mut *tx).await?;
        sqlx::query("UPDATE harnesses SET parent_harness_id = $3, updated_at = NOW() WHERE org_id = $1 AND parent_harness_id = $2 AND NOT is_built_in")
            .bind(o).bind(r).bind(w).execute(&mut *tx).await?;
        sqlx::query("UPDATE agent_triggers SET execution_harness_id = $3, updated_at = NOW() WHERE org_id = $1 AND execution_harness_id = $2")
            .bind(o).bind(r).bind(w).execute(&mut *tx).await?;
        sqlx::query("UPDATE sessions SET harness_id = $3 WHERE org_id = $1 AND harness_id = $2")
            .bind(o)
            .bind(r)
            .bind(w)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE organization_settings SET \
             default_harness_id = CASE WHEN default_harness_id = $2 THEN $3 ELSE default_harness_id END, \
             base_harness_id = CASE WHEN base_harness_id = $2 THEN $4 ELSE base_harness_id END, \
             updated_at = NOW() WHERE org_id = $1 AND (default_harness_id = $2 OR base_harness_id = $2)")
            .bind(o).bind(r).bind(d).bind(w).execute(&mut *tx).await?;
        sqlx::query("UPDATE harnesses SET status = 'archived', archived_at = COALESCE(archived_at, NOW()), \
             tags = array_append(array_remove(tags, 'deprecated'), 'deprecated'), updated_at = NOW() \
             WHERE org_id = $1 AND id = $2")
            .bind(o).bind(r).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    // ============================================
    // Harnesses (base configuration for sessions)
    // ============================================

    pub async fn create_harness(&self, org_id: i64, input: CreateHarnessRow) -> Result<HarnessRow> {
        let row = sqlx::query_as::<_, HarnessRow>(
            r#"
            INSERT INTO harnesses (org_id, name, display_name, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, icon, status, localizations)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, 'active', $18)
            RETURNING id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            "#,
        )
        .bind(org_id)
        .bind(&input.name)
        .bind(&input.display_name)
        .bind(&input.description)
        .bind(&input.intro_markdown)
        .bind(&input.short_description)
        .bind(&input.starters)
        .bind(&input.system_prompt)
        .bind(input.parent_harness_id.map(|id| id.uuid()))
        .bind(input.default_model_id.map(|m| m.uuid()))
        .bind(&input.tags)
        .bind(&input.initial_files)
        .bind(&input.mcp_servers)
        .bind(&input.network_access)
        .bind(&input.embedder_metadata)
        .bind(input.is_built_in)
        .bind(&input.icon)
        .bind(sqlx::types::Json(&input.localizations))
        .fetch_one(&self.pool)
        .await?;

        Ok(row)
    }

    /// Create harness with a specific ID, idempotent (ON CONFLICT DO NOTHING)
    /// Returns None if harness already exists with this ID
    /// Create or update harness with a specific ID (for seeding).
    /// Returns Some(row) if created or updated, None if unchanged.
    pub async fn create_harness_with_id(
        &self,
        org_id: i64,
        id: HarnessId,
        input: CreateHarnessRow,
    ) -> Result<Option<HarnessRow>> {
        let row = sqlx::query_as::<_, HarnessRow>(
            r#"
            INSERT INTO harnesses (id, org_id, name, display_name, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, icon, status, localizations)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, 'active', $19)
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                display_name = EXCLUDED.display_name,
                localizations = EXCLUDED.localizations,
                icon = EXCLUDED.icon,
                description = EXCLUDED.description,
                intro_markdown = EXCLUDED.intro_markdown,
                short_description = EXCLUDED.short_description,
                starters = EXCLUDED.starters,
                system_prompt = EXCLUDED.system_prompt,
                parent_harness_id = EXCLUDED.parent_harness_id,
                tags = EXCLUDED.tags,
                initial_files = EXCLUDED.initial_files,
                mcp_servers = EXCLUDED.mcp_servers,
                network_access = EXCLUDED.network_access,
                embedder_metadata = EXCLUDED.embedder_metadata,
                is_built_in = EXCLUDED.is_built_in,
                updated_at = NOW()
            WHERE
                harnesses.name IS DISTINCT FROM EXCLUDED.name
                OR harnesses.display_name IS DISTINCT FROM EXCLUDED.display_name
                OR harnesses.localizations IS DISTINCT FROM EXCLUDED.localizations
                OR harnesses.icon IS DISTINCT FROM EXCLUDED.icon
                OR harnesses.description IS DISTINCT FROM EXCLUDED.description
                OR harnesses.intro_markdown IS DISTINCT FROM EXCLUDED.intro_markdown
                OR harnesses.short_description IS DISTINCT FROM EXCLUDED.short_description
                OR harnesses.starters IS DISTINCT FROM EXCLUDED.starters
                OR harnesses.system_prompt IS DISTINCT FROM EXCLUDED.system_prompt
                OR harnesses.parent_harness_id IS DISTINCT FROM EXCLUDED.parent_harness_id
                OR harnesses.tags IS DISTINCT FROM EXCLUDED.tags
                OR harnesses.initial_files IS DISTINCT FROM EXCLUDED.initial_files
                OR harnesses.mcp_servers IS DISTINCT FROM EXCLUDED.mcp_servers
                OR harnesses.network_access IS DISTINCT FROM EXCLUDED.network_access
                OR harnesses.embedder_metadata IS DISTINCT FROM EXCLUDED.embedder_metadata
                OR harnesses.is_built_in IS DISTINCT FROM EXCLUDED.is_built_in
            RETURNING id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            "#,
        )
        .bind(id.uuid())
        .bind(org_id)
        .bind(&input.name)
        .bind(&input.display_name)
        .bind(&input.description)
        .bind(&input.intro_markdown)
        .bind(&input.short_description)
        .bind(&input.starters)
        .bind(&input.system_prompt)
        .bind(input.parent_harness_id.map(|id| id.uuid()))
        .bind(input.default_model_id.map(|m| m.uuid()))
        .bind(&input.tags)
        .bind(&input.initial_files)
        .bind(&input.mcp_servers)
        .bind(&input.network_access)
        .bind(&input.embedder_metadata)
        .bind(input.is_built_in)
        .bind(&input.icon)
        .bind(sqlx::types::Json(&input.localizations))
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Look up the owning org for a harness by its public_id, without scoping
    /// to a caller-supplied org. Gating by membership happens at the resolver endpoint.
    pub async fn get_harness_organization_id(&self, public_id: &str) -> Result<Option<i64>> {
        let Ok(id) = public_id.parse::<HarnessId>() else {
            return Ok(None);
        };
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT org_id FROM harnesses WHERE id = $1 LIMIT 1")
                .bind(id.uuid())
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(org_id,)| org_id))
    }

    pub async fn get_harness(&self, org_id: i64, id: HarnessId) -> Result<Option<HarnessRow>> {
        let row = sqlx::query_as::<_, HarnessRow>(
            r#"
            SELECT id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            FROM harnesses
            WHERE org_id = $1 AND id = $2
            "#,
        )
        .bind(org_id)
        .bind(id.uuid())
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn get_harness_ancestry_by_ids(
        &self,
        org_id: i64,
        ids: &[HarnessId],
    ) -> Result<Vec<HarnessRow>> {
        let ids: Vec<Uuid> = ids.iter().map(|id| id.uuid()).collect();
        Ok(sqlx::query_as::<_, HarnessRow>(
            r#"
            WITH RECURSIVE ancestry_ids(id) AS (
                SELECT id
                FROM harnesses
                WHERE org_id = $1 AND id = ANY($2)
                UNION
                SELECT parent.id
                FROM harnesses parent
                JOIN harnesses child ON child.parent_harness_id = parent.id
                JOIN ancestry_ids ancestry ON ancestry.id = child.id
                WHERE parent.org_id = $1
            )
            SELECT h.id, h.org_id, h.name, h.display_name, h.localizations, h.icon, h.description, h.system_prompt,
                   h.parent_harness_id, h.default_model_id, h.tags, h.status,
                   h.created_at, h.updated_at, h.archived_at, h.deleted_at,
                   h.initial_files, h.mcp_servers, h.network_access, h.embedder_metadata, h.is_built_in
            FROM harnesses h
            JOIN ancestry_ids ancestry ON ancestry.id = h.id
            "#,
        )
        .bind(org_id)
        .bind(&ids)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn get_harness_by_name(&self, org_id: i64, name: &str) -> Result<Option<HarnessRow>> {
        let row = sqlx::query_as::<_, HarnessRow>(
            r#"
            SELECT id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            FROM harnesses
            WHERE org_id = $1 AND name = $2 AND status != 'deleted'
            "#,
        )
        .bind(org_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn list_harnesses(
        &self,
        org_id: i64,
        search: Option<&str>,
        include_archived: bool,
    ) -> Result<Vec<HarnessRow>> {
        let (search_sql, patterns) = build_search_sql(
            search,
            "LOWER(COALESCE(display_name, name) || ' ' || name || ' ' || COALESCE(description, '') || ' ' || localizations::text)",
            2,
        );
        let status_sql = if include_archived {
            " AND status != 'deleted'"
        } else {
            " AND status = 'active'"
        };
        let sql = format!(
            r#"SELECT id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
                FROM harnesses
                WHERE org_id = $1{status_sql}{search_sql}
                ORDER BY created_at DESC"#
        );
        let mut query =
            sqlx::query_as::<_, HarnessRow>(sqlx::AssertSqlSafe(sql.as_str())).bind(org_id);
        for pat in &patterns {
            query = query.bind(pat);
        }
        Ok(query.fetch_all(&self.pool).await?)
    }

    /// Count user-created harnesses in an org (for resource limits). Includes
    /// active and archived; excludes soft-deleted rows. Built-in harnesses are
    /// system-seeded into every org and undeletable, so they must not consume a
    /// user's (or SaaS plan's) per-org budget.
    pub async fn count_harnesses_for_org(&self, org_id: i64) -> Result<i64> {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM harnesses WHERE org_id = $1 AND status != 'deleted' AND is_built_in = false",
        )
        .bind(org_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    pub async fn update_harness(
        &self,
        org_id: i64,
        id: HarnessId,
        input: UpdateHarness,
    ) -> Result<Option<HarnessRow>> {
        let row = sqlx::query_as::<_, HarnessRow>(
            r#"
            UPDATE harnesses
            SET
                name = COALESCE($3, name),
                display_name = COALESCE($4, display_name),
                description = COALESCE($5, description),
                intro_markdown = CASE WHEN $6 THEN $7 ELSE intro_markdown END,
                short_description = CASE WHEN $8 THEN $9 ELSE short_description END,
                starters = COALESCE($10, starters),
                system_prompt = CASE WHEN $11 THEN $12 ELSE system_prompt END,
                parent_harness_id = CASE
                    WHEN $13 THEN $14
                    ELSE parent_harness_id
                END,
                default_model_id = COALESCE($15, default_model_id),
                tags = COALESCE($16, tags),
                initial_files = COALESCE($17, initial_files),
                mcp_servers = COALESCE($18, mcp_servers),
                network_access = CASE WHEN $19 THEN $20 ELSE network_access END,
                embedder_metadata = COALESCE($21, embedder_metadata),
                status = COALESCE($22, status),
                localizations = COALESCE($23, localizations),
                updated_at = NOW()
            WHERE org_id = $1 AND id = $2
            RETURNING id, org_id, name, display_name, localizations, icon, description, intro_markdown, short_description, starters, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            "#,
        )
        .bind(org_id)
        .bind(id.uuid())
        .bind(&input.name)
        .bind(&input.display_name)
        .bind(&input.description)
        .bind(input.intro_markdown.is_some())
        .bind(input.intro_markdown.clone().flatten())
        .bind(input.short_description.is_some())
        .bind(input.short_description.clone().flatten())
        .bind(&input.starters)
        .bind(input.system_prompt.is_some())
        .bind(input.system_prompt.clone().flatten())
        .bind(input.parent_harness_id.is_some())
        .bind(input.parent_harness_id.flatten().map(|id| id.uuid()))
        .bind(input.default_model_id.map(|m| m.uuid()))
        .bind(&input.tags)
        .bind(&input.initial_files)
        .bind(&input.mcp_servers)
        .bind(input.network_access.is_some())
        .bind(input.network_access.flatten())
        .bind(&input.embedder_metadata)
        .bind(&input.status)
        .bind(input.localizations.as_ref().map(sqlx::types::Json))
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Move live bindings off the retired preview. Keep its row for immutable
    /// usage/evaluation history; those records must never be rewritten.
    pub async fn consolidate_platform_chat(&self, org_id: i64) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let removed_flag = sqlx::query(
            "DELETE FROM org_feature_flags WHERE org_id = $1 AND flag_name = 'platform_chat_v2'",
        )
        .bind(org_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        let ids: Option<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT old.id, canonical.id FROM harnesses old JOIN harnesses canonical \
             ON canonical.org_id = old.org_id AND canonical.name = 'platform-chat' \
             AND canonical.is_built_in AND canonical.status = 'active' \
             WHERE old.org_id = $1 AND old.name = 'platform-chat-v2' \
             AND old.is_built_in AND old.status != 'deleted' FOR UPDATE OF old, canonical",
        )
        .bind(org_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((old, canonical)) = ids else {
            tx.commit().await?;
            return Ok(removed_flag);
        };
        for statement in [
            "UPDATE sessions SET harness_id = $3 WHERE org_id = $1 AND harness_id = $2",
            "UPDATE agents SET harness_id = $3 WHERE org_id = $1 AND harness_id = $2",
            "UPDATE harnesses SET parent_harness_id = $3 WHERE org_id = $1 AND parent_harness_id = $2",
            "UPDATE organization_settings SET default_harness_id = $3 WHERE org_id = $1 AND default_harness_id = $2",
            "UPDATE organization_settings SET base_harness_id = $3 WHERE org_id = $1 AND base_harness_id = $2",
            "UPDATE agent_triggers SET execution_harness_id = $3 WHERE org_id = $1 AND execution_harness_id = $2",
        ] {
            sqlx::query(statement)
                .bind(org_id)
                .bind(old)
                .bind(canonical)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE harnesses SET status = 'deleted', deleted_at = NOW(), updated_at = NOW() WHERE org_id = $1 AND id = $2")
            .bind(org_id)
            .bind(old)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn list_child_harnesses(
        &self,
        org_id: i64,
        parent_id: HarnessId,
    ) -> Result<Vec<HarnessRow>> {
        Ok(sqlx::query_as::<_, HarnessRow>(
            r#"
            SELECT id, org_id, name, display_name, localizations, icon, description, system_prompt, parent_harness_id, default_model_id, tags, initial_files, mcp_servers, network_access, embedder_metadata, is_built_in, status, created_at, updated_at, archived_at, deleted_at
            FROM harnesses
            WHERE org_id = $1 AND parent_harness_id = $2 AND status != 'deleted'
            ORDER BY created_at DESC
            "#,
        )
        .bind(org_id)
        .bind(parent_id.uuid())
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_harness(&self, org_id: i64, id: HarnessId) -> Result<bool> {
        // Archive instead of hard delete
        let result = sqlx::query(
            r#"
            UPDATE harnesses
            SET status = 'archived', archived_at = COALESCE(archived_at, NOW()), updated_at = NOW()
            WHERE org_id = $1 AND id = $2 AND status = 'active'
            "#,
        )
        .bind(org_id)
        .bind(id.uuid())
        .execute(&self.pool)
        .await?;

        Ok(result.rows_affected() > 0)
    }

    pub async fn destroy_harness(&self, org_id: i64, id: HarnessId) -> Result<bool> {
        let result = sqlx::query(
            r#"
            UPDATE harnesses
            SET status = 'deleted', deleted_at = COALESCE(deleted_at, NOW()), updated_at = NOW()
            WHERE org_id = $1 AND id = $2 AND status = 'archived'
            "#,
        )
        .bind(org_id)
        .bind(id.uuid())
        .execute(&self.pool)
        .await?;

        Ok(result.rows_affected() > 0)
    }

    // ============================================
    // Harness Capabilities
    // ============================================

    /// Get capabilities for a harness, ordered by position
    pub async fn get_harness_capabilities(
        &self,
        harness_id: Uuid,
    ) -> Result<Vec<HarnessCapabilityRow>> {
        let rows = sqlx::query_as::<_, HarnessCapabilityRow>(sql!(
            r#"
            SELECT {HarnessCapabilityRow}
            FROM harness_capabilities
            WHERE harness_id = $1
            ORDER BY position ASC
            "#
        ))
        .bind(harness_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    pub async fn get_harness_capabilities_by_harness_ids(
        &self,
        org_id: i64,
        harness_ids: &[HarnessId],
    ) -> Result<Vec<HarnessCapabilityRow>> {
        let harness_ids: Vec<Uuid> = harness_ids.iter().map(|id| id.uuid()).collect();
        Ok(sqlx::query_as::<_, HarnessCapabilityRow>(sql!(
            r#"
            SELECT {HarnessCapabilityRow as hc}
            FROM harness_capabilities hc
            JOIN harnesses h ON h.id = hc.harness_id
            WHERE h.org_id = $1 AND hc.harness_id = ANY($2)
            ORDER BY hc.harness_id, hc.position ASC
            "#
        ))
        .bind(org_id)
        .bind(&harness_ids)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Set capabilities for a harness (replaces existing capabilities)
    /// capabilities: list of (capability_id, position, config) tuples
    pub async fn set_harness_capabilities(
        &self,
        harness_id: Uuid,
        capabilities: Vec<(String, i32, serde_json::Value)>,
    ) -> Result<Vec<HarnessCapabilityRow>> {
        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM harness_capabilities WHERE harness_id = $1")
            .bind(harness_id)
            .execute(&mut *tx)
            .await?;

        for (capability_id, position, config) in &capabilities {
            sqlx::query(
                r#"
                INSERT INTO harness_capabilities (harness_id, capability_id, position, config)
                VALUES ($1, $2, $3, $4)
                "#,
            )
            .bind(harness_id)
            .bind(capability_id)
            .bind(position)
            .bind(config)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;

        self.get_harness_capabilities(harness_id).await
    }

    /// Count how many active harnesses reference each capability ID, scoped to an org.
    /// Skips harnesses that are archived or deleted.
    pub async fn count_harness_capability_references(
        &self,
        org_id: i64,
    ) -> Result<HashMap<String, u64>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            r#"
            SELECT hc.capability_id, COUNT(*) AS count
            FROM harness_capabilities hc
            JOIN harnesses h ON h.id = hc.harness_id
            WHERE h.org_id = $1 AND h.status = 'active'
            GROUP BY hc.capability_id
            "#,
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|(id, c)| (id, c.max(0) as u64))
            .collect())
    }

    /// Count how many active harnesses reference a single capability ID, scoped to an org.
    pub async fn count_harnesses_for_capability(
        &self,
        org_id: i64,
        capability_id: &str,
    ) -> Result<u64> {
        let (count,): (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*)
            FROM harness_capabilities hc
            JOIN harnesses h ON h.id = hc.harness_id
            WHERE h.org_id = $1 AND h.status = 'active' AND hc.capability_id = $2
            "#,
        )
        .bind(org_id)
        .bind(capability_id)
        .fetch_one(&self.pool)
        .await?;

        Ok(count.max(0) as u64)
    }
}
