//! Verified runtime subjects; management identity is never a credential subject.
use super::{ActorRow, CreateActorRow, StorageBackend, *};
use anyhow::{Result, bail};
use everruns_contracts::typed_id::{ActorId, SessionId};
use uuid::Uuid;

mod continuations;
pub mod links;

#[derive(Debug, Clone)]
pub struct VerifiedRuntimeIdentity {
    pub org_id: i64,
    pub provider: String,
    pub realm: String,
    pub subject: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub management_user_id: Option<Uuid>,
}

/// Rows already verified earlier in a request, reused by
/// [`StorageBackend::record_runtime_invocation_with`].
#[derive(Debug, Default, Clone, Copy)]
pub struct InvocationRows<'a> {
    /// The management user and the row `default_actor` returned for it.
    pub default_subject: Option<(Uuid, &'a ActorRow)>,
    /// The responder agent row.
    pub responder: Option<&'a AgentRow>,
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct ActorBindingRow {
    pub id: Uuid,
    pub org_id: i64,
    pub actor_id: ActorId,
    pub status: String,
    pub provider: String,
    pub realm: String,
    pub subject: String,
    pub management_user_id: Option<Uuid>,
    /// Set when the person proved they own this account and joined it to
    /// themselves (self-service linking); unset for bindings made on first use.
    #[sqlx(default)]
    pub linked_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl StorageBackend {
    pub async fn register_connection_setup(
        &self,
        state: &str,
        provider: &str,
        hash: &[u8],
        expires_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        if state.is_empty() || state.len() > 128 || provider.len() > 128 || hash.len() != 32 {
            bail!("Invalid setup state");
        }
        {
            let db = self.database();
            sqlx::query("DELETE FROM connection_setup_states WHERE state IN (SELECT state FROM connection_setup_states WHERE expires_at<now() LIMIT 1000)").execute(db.pool()).await?;
            sqlx::query("INSERT INTO connection_setup_states(state,provider,payload_hash,expires_at) VALUES($1,$2,$3,$4)").bind(state).bind(provider).bind(hash).bind(expires_at).execute(db.pool()).await?;
        }
        Ok(())
    }
    pub async fn consume_connection_setup(
        &self,
        state: &str,
        provider: &str,
        hash: &[u8],
    ) -> Result<bool> {
        {
            let db = self.database();
            Ok(sqlx::query("DELETE FROM connection_setup_states WHERE state=$1 AND provider=$2 AND payload_hash=$3 AND expires_at>now()").bind(state).bind(provider).bind(hash).execute(db.pool()).await?.rows_affected()==1)
        }
    }

    pub async fn resolve_runtime_identity(
        &self,
        input: VerifiedRuntimeIdentity,
    ) -> Result<ActorRow> {
        if input.provider.is_empty()
            || input.realm.is_empty()
            || input.subject.is_empty()
            || input.provider.len() > 128
            || input.name.trim().is_empty()
            || input.subject.len() > 1024
            || input.realm.len() > 1024
            || input.name.len() > 255
        {
            bail!("Invalid runtime identity");
        }
        let key =
            serde_json::to_string(&(input.org_id, &input.provider, &input.realm, &input.subject))?;
        let id = ActorId::from_uuid(Uuid::new_v5(&Uuid::NAMESPACE_URL, key.as_bytes()));
        // Identity creation can participate in an enclosing enrollment transaction.
        // Binding writes must see its uncommitted actor on the same connection.
        let binding = {
            let db = self.database();
            sqlx::query_as::<_, ActorBindingRow>("SELECT * FROM actor_bindings WHERE org_id=$1 AND provider=$2 AND realm=$3 AND subject=$4")
                .bind(input.org_id).bind(&input.provider).bind(&input.realm).bind(&input.subject).fetch_optional(db.tx_pool()).await?
        };
        if let Some(binding) = binding {
            if binding.status != "active" {
                bail!("Identity binding revoked");
            }
            return self
                .get_actor(input.org_id, binding.actor_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Runtime identity unavailable"));
        }
        // The deterministic id plus unique binding key arbitrate concurrent first use.
        self.create_actor(CreateActorRow {
            org_id: input.org_id,
            id,
            usage: "end_user".into(),
            name: input.name,
            description: None,
            avatar_url: input.avatar_url,
            locale: None,
            timezone: None,
        })
        .await?;
        let binding = ActorBindingRow {
            id: Uuid::now_v7(),
            org_id: input.org_id,
            actor_id: id,
            status: "active".into(),
            provider: input.provider,
            realm: input.realm,
            subject: input.subject,
            management_user_id: input.management_user_id,
            linked_at: None,
        };
        {
            let db = self.database();
            // A default binding also has a unique (org, management user) index.
            // Arbitrate every index, then read only this verified identity's
            // winner: a conflict must never select another subject's account.
            sqlx::query("INSERT INTO actor_bindings (id,org_id,actor_id,provider,realm,subject,management_user_id) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
                .bind(binding.id).bind(binding.org_id).bind(binding.actor_id).bind(&binding.provider).bind(&binding.realm).bind(&binding.subject).bind(binding.management_user_id).execute(db.tx_pool()).await?;
        }
        let winner = {
            let db = self.database();
            sqlx::query_as::<_,ActorBindingRow>("SELECT * FROM actor_bindings WHERE org_id=$1 AND provider=$2 AND realm=$3 AND subject=$4").bind(binding.org_id).bind(&binding.provider).bind(&binding.realm).bind(&binding.subject).fetch_one(db.tx_pool()).await?
        };
        if winner.status != "active" {
            bail!("Identity binding revoked");
        }
        self.get_actor(input.org_id, winner.actor_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Runtime identity unavailable"))
    }

    pub async fn list_pending_connections(&self, user: Uuid) -> Result<Vec<UserConnectionRow>> {
        {
            let db = self.database();
            Ok(sqlx::query_as("SELECT * FROM pending_user_connections WHERE user_id=$1 ORDER BY provider LIMIT 100").bind(user).fetch_all(db.pool()).await?)
        }
    }
    pub async fn migrate_pending_connection(
        &self,
        org: i64,
        user: Uuid,
        connection: Uuid,
    ) -> Result<bool> {
        let target = self.default_actor(org, user).await?;
        if target.status != "active" {
            bail!("Runtime account inactive");
        }
        {
            let db = self.database();
            let mut tx = everruns_durable::begin_transaction(db.pool()).await?;
            let row = sqlx::query_as::<_, UserConnectionRow>(
                "SELECT * FROM pending_user_connections WHERE id=$1 AND user_id=$2 FOR UPDATE",
            )
            .bind(connection)
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(c) = row else { return Ok(false) };
            let result=sqlx::query("INSERT INTO actor_connections (id,actor_id,provider,connection_type,provider_user_id,provider_username,access_token_encrypted,refresh_token_encrypted,scopes,expires_at,installation_id,provider_metadata,created_at,updated_at) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14 FROM actors v JOIN organization_members m ON m.org_id=v.org_id WHERE v.id=$2 AND v.org_id=$15 AND v.status='active' AND m.user_id=$16 ON CONFLICT(actor_id,provider) DO NOTHING")
                    .bind(c.id).bind(target.id).bind(&c.provider).bind(&c.connection_type).bind(&c.provider_user_id).bind(&c.provider_username)
                    .bind(&c.access_token_encrypted).bind(&c.refresh_token_encrypted).bind(&c.scopes).bind(c.expires_at).bind(c.installation_id).bind(&c.provider_metadata).bind(c.created_at).bind(c.updated_at).bind(org).bind(user).execute(&mut *tx).await?;
            if result.rows_affected() != 1 {
                bail!("Destination already has this provider or membership was revoked");
            }
            sqlx::query("UPDATE leased_resources SET pending_connection_id=NULL,metadata=metadata-'connection_migration_pending' WHERE pending_connection_id=$1 AND owner_user_id=$2").bind(c.id).bind(target.id).execute(&mut *tx).await?;
            // Other organizations keep their own owner and require an explicit new grant.
            sqlx::query("UPDATE leased_resources SET pending_connection_id=NULL WHERE pending_connection_id=$1").bind(c.id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM pending_user_connections WHERE id=$1 AND user_id=$2")
                .bind(c.id)
                .bind(user)
                .execute(&mut *tx)
                .await?;
            everruns_durable::commit_transaction(tx).await?;
            Ok(true)
        }
    }

    pub async fn default_actor(&self, org_id: i64, user_id: Uuid) -> Result<ActorRow> {
        let user = self
            .get_user(user_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Management account not found"))?;
        if !self
            .list_user_organizations(user_id)
            .await?
            .iter()
            .any(|m| m.org_id == org_id)
        {
            bail!("Management account is not a member of this organization");
        }
        self.resolve_runtime_identity(VerifiedRuntimeIdentity {
            org_id,
            provider: "everruns".into(),
            realm: org_id.to_string(),
            subject: user_id.to_string(),
            name: user.name,
            avatar_url: user.avatar_url,
            management_user_id: Some(user_id),
        })
        .await
    }

    pub async fn list_actor_bindings(
        &self,
        org_id: i64,
        id: ActorId,
    ) -> Result<Vec<ActorBindingRow>> {
        {
            let db = self.database();
            Ok(sqlx::query_as("SELECT * FROM actor_bindings WHERE org_id=$1 AND actor_id=$2 AND status='active' ORDER BY provider,realm,subject").bind(org_id).bind(id).fetch_all(db.pool()).await?)
        }
    }

    /// Keep a tombstone: the same external subject must never reclaim private state after unlinking.
    pub async fn revoke_actor_binding(
        &self,
        org: i64,
        user: ActorId,
        binding: Uuid,
    ) -> Result<bool> {
        {
            let db = self.database();
            Ok(sqlx::query("UPDATE actor_bindings SET status='revoked' WHERE id=$1 AND org_id=$2 AND actor_id=$3 AND management_user_id IS NULL AND status='active'").bind(binding).bind(org).bind(user).execute(db.pool()).await?.rows_affected()==1)
        }
    }

    pub async fn list_actor_sessions(&self, org: i64, user: ActorId) -> Result<Vec<SessionRow>> {
        {
            let db = self.database();
            Ok(sqlx::query_as("SELECT s.* FROM sessions s LEFT JOIN principals p ON p.id=s.owner_principal_id LEFT JOIN agents a ON a.id=s.agent_id WHERE s.org_id=$1 AND s.deleted_at IS NULL AND s.status<>'deleted' AND ((p.org_id=$1 AND p.kind='actor' AND p.subject_id IN (SELECT $2::uuid UNION SELECT id FROM actors WHERE org_id=$1 AND merged_into_actor_id=$2)) OR s.actor_id=$2 OR a.actor_id=$2 OR EXISTS(SELECT 1 FROM session_participants sp JOIN principals pp ON pp.id=sp.principal_id WHERE sp.org_id=$1 AND sp.session_id=s.id AND pp.kind='actor' AND pp.subject_id IN (SELECT $2::uuid UNION SELECT id FROM actors WHERE org_id=$1 AND merged_into_actor_id=$2))) ORDER BY s.updated_at DESC LIMIT 100").bind(org).bind(user).fetch_all(db.pool()).await?)
        }
    }

    pub async fn rotate_runtime_connection(
        &self,
        expected: &[u8],
        input: UpdateOAuthConnectionTokens,
    ) -> Result<Option<ActorConnectionRow>> {
        {
            let db = self.database();
            Ok(sqlx::query_as("UPDATE actor_connections SET access_token_encrypted=$3,refresh_token_encrypted=$4,expires_at=$5,scopes=COALESCE($6,scopes),provider_metadata=provider_metadata-'reconnect_required',updated_at=now() WHERE id=$1 AND access_token_encrypted=$2 AND connection_type='oauth' RETURNING *").bind(input.connection_id).bind(expected).bind(input.access_token_encrypted).bind(input.refresh_token_encrypted).bind(input.expires_at).bind(input.scopes).fetch_optional(db.pool()).await?)
        }
    }
    /// Mark a grant that can no longer produce a token as needing sign-in
    /// again, unless it changed meanwhile (someone signed in again, or another
    /// replica refreshed it). The row is kept: a person signing in again
    /// replaces it, and Health and the MCP tab read the mark
    /// (`connection_resolver::grant_health`).
    pub async fn mark_runtime_connection_reconnect_required(
        &self,
        id: Uuid,
        expected: &[u8],
        reason: &str,
    ) -> Result<bool> {
        let db = self.database();
        Ok(sqlx::query(
            "UPDATE actor_connections SET provider_metadata = \
                COALESCE(provider_metadata, '{}'::jsonb) || jsonb_build_object( \
                    'reconnect_required', jsonb_build_object('reason', $3::text, 'at', now())), \
                updated_at = now() \
             WHERE id = $1 AND access_token_encrypted = $2",
        )
        .bind(id)
        .bind(expected)
        .bind(reason)
        .execute(db.pool())
        .await?
        .rows_affected()
            == 1)
    }
    pub async fn rotate_runtime_session_grant(
        &self,
        expected: &McpOAuthSessionCredentialsRow,
        input: UpsertMcpOAuthSessionCredentials,
    ) -> Result<bool> {
        let access = everruns_core::mcp_oauth_session_secret_name(input.server_id, "access_token");
        let fields = [
            (access.clone(), Some(input.access_token_encrypted)),
            (
                everruns_core::mcp_oauth_session_secret_name(input.server_id, "refresh_token"),
                input.refresh_token_encrypted,
            ),
            (
                everruns_core::mcp_oauth_session_secret_name(input.server_id, "expires_at"),
                input.expires_at_encrypted,
            ),
        ];
        {
            let db = self.database();
            let mut tx = everruns_durable::begin_transaction(db.pool()).await?;
            let current: Option<SessionSecretRow> = sqlx::query_as(
                "SELECT * FROM session_secrets WHERE session_id=$1 AND name=$2 FOR UPDATE",
            )
            .bind(input.session_id)
            .bind(access)
            .fetch_optional(&mut *tx)
            .await?;
            if !current.is_some_and(|r| {
                r.actor_id == expected.actor_id
                    && r.value_encrypted == expected.access_token_encrypted
            }) {
                return Ok(false);
            }
            for (name, value) in fields {
                if let Some(value) = value {
                    sqlx::query("INSERT INTO session_secrets(session_id,name,value_encrypted,actor_id) VALUES($1,$2,$3,$4) ON CONFLICT(session_id,name) DO UPDATE SET value_encrypted=EXCLUDED.value_encrypted,actor_id=EXCLUDED.actor_id,updated_at=now()").bind(input.session_id).bind(name).bind(value).bind(input.actor_id).execute(&mut *tx).await?;
                } else {
                    sqlx::query("DELETE FROM session_secrets WHERE session_id=$1 AND name=$2")
                        .bind(input.session_id)
                        .bind(name)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            everruns_durable::commit_transaction(tx).await?;
            Ok(true)
        }
    }

    /// Delegated runs share the Playground root's private-resource boundary.
    pub async fn is_playground_session(&self, id: SessionId) -> Result<bool> {
        let Some(row) = self.get_session_unscoped(id).await? else {
            return Ok(false);
        };
        if row.source == "playground" {
            return Ok(true);
        }
        if let Some(root) = row.root_session_id.filter(|root| *root != id) {
            return Ok(self
                .get_session_unscoped(root)
                .await?
                .is_some_and(|root| root.source == "playground"));
        }
        Ok(false)
    }

    pub async fn record_runtime_invocation(
        &self,
        org_id: i64,
        session_id: SessionId,
        message_id: Uuid,
        subject: Option<ActorId>,
        management_user_id: Option<Uuid>,
        responder_agent_id: Option<Uuid>,
    ) -> Result<()> {
        self.record_runtime_invocation_with(
            org_id,
            session_id,
            message_id,
            subject,
            management_user_id,
            responder_agent_id,
            InvocationRows::default(),
        )
        .await
    }

    /// Same checks as [`Self::record_runtime_invocation`], reusing rows the
    /// caller loaded earlier in the same request instead of reading them
    /// again. A supplied row is used only when it is the exact record being
    /// checked; anything else falls back to a fresh read, so the checks never
    /// weaken.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_runtime_invocation_with(
        &self,
        org_id: i64,
        session_id: SessionId,
        message_id: Uuid,
        subject: Option<ActorId>,
        management_user_id: Option<Uuid>,
        responder_agent_id: Option<Uuid>,
        rows: InvocationRows<'_>,
    ) -> Result<()> {
        self.validate_runtime_invocation_identity(
            org_id,
            subject,
            management_user_id,
            responder_agent_id,
            rows,
        )
        .await?;
        {
            let db = self.database();
            let result=sqlx::query("INSERT INTO runtime_invocations (input_message_id,org_id,session_id,actor_id,management_user_id,responder_agent_id) SELECT $1,$2,$3,$4,$5,$6 FROM sessions WHERE id=$3 AND org_id=$2 ON CONFLICT (input_message_id) DO UPDATE SET input_message_id=EXCLUDED.input_message_id WHERE runtime_invocations.org_id=EXCLUDED.org_id AND runtime_invocations.session_id=EXCLUDED.session_id AND runtime_invocations.actor_id IS NOT DISTINCT FROM EXCLUDED.actor_id AND runtime_invocations.management_user_id IS NOT DISTINCT FROM EXCLUDED.management_user_id AND runtime_invocations.responder_agent_id IS NOT DISTINCT FROM EXCLUDED.responder_agent_id")
                .bind(message_id).bind(org_id).bind(session_id).bind(subject).bind(management_user_id).bind(responder_agent_id).execute(db.tx_pool()).await?;
            if result.rows_affected() != 1 {
                bail!("Invocation not found or identity cannot be changed");
            }
        }
        Ok(())
    }

    /// Record the invocation of a message `person`'s own schedule sends: the
    /// turn runs as them while they are not there, so tools that change what
    /// is theirs refuse it ([`Self::runtime_invocation_unattended`]). Call it
    /// before the message is admitted; a retry with the same id is a no-op.
    pub async fn record_unattended_invocation(
        &self,
        org_id: i64,
        session_id: SessionId,
        message_id: Uuid,
        person: ActorId,
        responder_agent_id: Option<Uuid>,
    ) -> Result<()> {
        self.record_runtime_invocation(
            org_id,
            session_id,
            message_id,
            Some(person),
            None,
            responder_agent_id,
        )
        .await?;
        sqlx::query("UPDATE runtime_invocations SET unattended = true WHERE org_id = $1 AND session_id = $2 AND input_message_id = $3")
            .bind(org_id).bind(session_id).bind(message_id).execute(self.database().tx_pool()).await?;
        Ok(())
    }

    /// Whether the turn runs as a person who is not there, or took in a
    /// message of one: a schedule that fires while a turn is going (or waits
    /// for an answer) joins it, and what it reads could steer the rest.
    pub async fn runtime_invocation_unattended(
        &self,
        session: SessionId,
        message: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM runtime_invocations turn JOIN runtime_invocations joined ON joined.session_id=turn.session_id AND joined.unattended AND (joined.input_message_id=turn.input_message_id OR joined.created_at>=turn.created_at) WHERE turn.session_id=$1 AND turn.input_message_id=$2)")
            .bind(session).bind(message).fetch_one(self.database().pool()).await?)
    }

    /// Record the invocation for a message the platform injects into a
    /// session (a task wake-up). It continues the session's latest invocation:
    /// same person, same management user, same responder. A session nobody
    /// has invoked yet gets an anonymous invocation for `responder_agent_id`,
    /// as a scheduled message does.
    ///
    /// THREAT[TM-AUTHZ]: the identity comes only from this session's own
    /// latest invocation (ids are UUIDv7, so the largest is the newest), never
    /// from the task that caused the wake, so a wake cannot run as anyone the
    /// session was not already running as.
    pub async fn record_continued_runtime_invocation(
        &self,
        org_id: i64,
        session_id: SessionId,
        message_id: Uuid,
        responder_agent_id: Option<Uuid>,
    ) -> Result<()> {
        let db = self.database();
        let result = sqlx::query("INSERT INTO runtime_invocations (input_message_id,org_id,session_id,actor_id,management_user_id,responder_agent_id,unattended) SELECT $1,s.org_id,s.id,prev.actor_id,prev.management_user_id,CASE WHEN prev.input_message_id IS NULL THEN $4 ELSE prev.responder_agent_id END,COALESCE(prev.unattended,false) FROM sessions s LEFT JOIN LATERAL (SELECT r.input_message_id,r.actor_id,r.management_user_id,r.responder_agent_id,r.unattended FROM runtime_invocations r WHERE r.session_id=s.id AND r.org_id=s.org_id ORDER BY r.input_message_id DESC LIMIT 1) prev ON true WHERE s.id=$3 AND s.org_id=$2 ON CONFLICT (input_message_id) DO NOTHING")
            .bind(message_id).bind(org_id).bind(session_id).bind(responder_agent_id).execute(db.pool()).await?;
        if result.rows_affected() != 1 {
            bail!("Session not found for the continued invocation");
        }
        Ok(())
    }

    pub async fn runtime_invocation_exists(
        &self,
        session: SessionId,
        message: Uuid,
    ) -> Result<bool> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM runtime_invocations WHERE session_id=$1 AND input_message_id=$2)").bind(session).bind(message).fetch_one(db.pool()).await?)
        }
    }
    pub async fn runtime_invocation_has_subject(
        &self,
        session: SessionId,
        message: Uuid,
    ) -> Result<bool> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM runtime_invocations r JOIN actors v ON v.id=r.actor_id AND v.org_id=r.org_id WHERE r.session_id=$1 AND r.input_message_id=$2 AND v.usage<>'application')").bind(session).bind(message).fetch_one(db.pool()).await?)
        }
    }
    pub async fn runtime_invocation_responder(
        &self,
        session: SessionId,
        message: Uuid,
    ) -> Result<Option<Uuid>> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar::<_,Option<Uuid>>("SELECT responder_agent_id FROM runtime_invocations WHERE session_id=$1 AND input_message_id=$2").bind(session).bind(message).fetch_optional(db.pool()).await?.flatten())
        }
    }
    pub async fn runtime_invocation_management_user(
        &self,
        session: SessionId,
        message: Uuid,
    ) -> Result<Option<Uuid>> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar::<_,Option<Uuid>>("SELECT management_user_id FROM runtime_invocations WHERE session_id=$1 AND input_message_id=$2").bind(session).bind(message).fetch_optional(db.pool()).await?.flatten())
        }
    }
    /// The responder agent of an automated invocation: one recorded with no
    /// management user and no end user (a schedule, webhook or event message).
    /// `None` when the invocation is missing or a person sent it.
    pub async fn runtime_invocation_automated_responder(
        &self,
        session_id: SessionId,
        message_id: Uuid,
    ) -> Result<Option<Option<Uuid>>> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar::<_, Option<Uuid>>("SELECT r.responder_agent_id FROM runtime_invocations r LEFT JOIN actors v ON v.id=r.actor_id AND v.org_id=r.org_id WHERE r.session_id=$1 AND r.input_message_id=$2 AND r.management_user_id IS NULL AND (r.actor_id IS NULL OR v.usage='application')").bind(session_id).bind(message_id).fetch_optional(db.pool()).await?)
        }
    }
    pub async fn runtime_invocation_subject(
        &self,
        session_id: SessionId,
        message_id: Uuid,
    ) -> Result<Option<ActorId>> {
        {
            let db = self.database();
            Ok(sqlx::query_scalar::<_, Option<ActorId>>("SELECT r.actor_id FROM runtime_invocations r JOIN actors v ON v.id=r.actor_id AND v.org_id=r.org_id WHERE r.session_id=$1 AND r.input_message_id=$2 AND v.status='active' AND v.usage='end_user'").bind(session_id).bind(message_id).fetch_optional(db.pool()).await?.flatten())
        }
    }
    async fn validate_runtime_invocation_identity(
        &self,
        org_id: i64,
        subject: Option<ActorId>,
        management_user_id: Option<Uuid>,
        responder_agent_id: Option<Uuid>,
        rows: InvocationRows<'_>,
    ) -> Result<()> {
        // `default_subject` is `default_actor(org_id, management_user)`
        // as resolved by the caller in this request.
        let default_subject = rows
            .default_subject
            .filter(|(user, row)| Some(*user) == management_user_id && row.org_id == org_id)
            .map(|(_, row)| row);
        if let Some(id) = subject {
            let reused = default_subject.filter(|row| row.id == id).cloned();
            let row = match reused {
                Some(row) => row,
                None => self
                    .get_actor(org_id, id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Runtime subject not found"))?,
            };
            // An agent key's application speaks for itself; it is never a
            // person (`runtime_invocation_subject` ignores it).
            if row.status != "active" || (row.usage != "end_user" && row.usage != "application") {
                bail!("Runtime subject is not an active end user or application");
            }
        }
        if let Some(agent) = responder_agent_id {
            let reused = rows
                .responder
                .filter(|row| row.id.uuid() == agent && row.org_id == org_id)
                .cloned();
            let row = match reused {
                Some(row) => Some(row),
                None => self.get_agent_config(org_id, agent.into()).await?,
            };
            if row.is_none_or(|a| a.status != "active") {
                bail!("Responder not available in this organization");
            }
        }
        if let Some(user) = management_user_id {
            let id = match default_subject {
                Some(row) => row.id,
                None => self.default_actor(org_id, user).await?.id,
            };
            if subject != Some(id) {
                bail!("Management authorization must match the verified default runtime subject");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
