//! Tenant-scoped signing and policy persistence. The deployment fixes the issuer
//! namespace. Administrators never supply key material.
use super::*;
use crate::storage::EncryptionService;
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use sqlx::{PgConnection, PgPool};

#[derive(Clone)]
pub(in crate::injected) struct Managed {
    pub(super) org: i64,
    pub(super) issuer: String,
    pub(super) pool: PgPool,
    pub(super) encryption: Arc<EncryptionService>,
}

#[derive(Default)]
pub(super) struct Event<'a> {
    pub(super) agent: Option<String>,
    pub(super) revision: Option<i64>,
    pub(super) session: Option<Uuid>,
    pub(super) user: Option<Uuid>,
    pub(super) tool: Option<&'a str>,
}

impl Managed {
    pub(super) async fn provisioned(&self) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workload_signers WHERE org_id=$1 AND issuer=$2)",
        )
        .bind(self.org)
        .bind(&self.issuer)
        .fetch_one(&self.pool)
        .await?)
    }

    pub(super) async fn log(
        &self,
        conn: &mut PgConnection,
        event: &str,
        info: Event<'_>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO workload_events(org_id,event,agent,revision,session_id,user_id,tool) VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(self.org).bind(event).bind(info.agent).bind(info.revision)
            .bind(info.session).bind(info.user).bind(info.tool).execute(conn).await?;
        Ok(())
    }

    pub(super) async fn keys(&self) -> Result<Vec<Value>> {
        Ok(sqlx::query_scalar("SELECT jwk FROM workload_signers WHERE org_id=$1 AND issuer=$2
            UNION ALL SELECT r.jwk FROM workload_retired_keys r JOIN workload_signers s USING(org_id)
            WHERE r.org_id=$1 AND s.issuer=$2 AND r.expires_at > now()")
            .bind(self.org).bind(&self.issuer).fetch_all(&self.pool).await?)
    }

    // An explicit admin action provisions the first key. Rotate on the first
    // authorized use after 90 days. Serialize changes across server replicas.
    pub(super) async fn signer(&self, rotate_by: Option<Uuid>) -> Result<Arc<WorkloadIssuer>> {
        let mut tx = everruns_durable::begin_transaction(&self.pool).await?;
        // Only provisioning needs to serialize the absence of a signer.
        if rotate_by.is_some() {
            sqlx::query("SELECT org_id FROM organizations WHERE org_id=$1 FOR NO KEY UPDATE")
                .bind(self.org)
                .fetch_one(&mut *tx)
                .await?;
        }
        let current: Option<(String, Uuid, Vec<u8>, bool, bool)> = sqlx::query_as(
            "SELECT issuer,kid,key_encrypted,rotated_at <= now()-interval '90 days',
             rotated_at <= now()-interval '5 minutes' FROM workload_signers WHERE org_id=$1 FOR UPDATE")
            .bind(self.org).fetch_optional(&mut *tx).await?;
        if let Some((issuer, kid, cipher, due, can_rotate)) = current {
            ensure!(issuer == self.issuer, "issuer changed");
            if !due && rotate_by.is_none() {
                let secret = self.encryption.decrypt(&cipher)?;
                let der = secret
                    .strip_prefix(format!("wag:{}:{kid}:", self.issuer).as_bytes())
                    .ok_or_else(|| anyhow!("invalid key context"))?;
                let key = WorkloadIssuer::new(issuer, kid.to_string(), der)?;
                everruns_durable::commit_transaction(tx).await?;
                return Ok(Arc::new(key));
            }
            ensure!(can_rotate, "rotation too frequent");
            sqlx::query("DELETE FROM workload_retired_keys WHERE org_id=$1 AND expires_at<=now()")
                .bind(self.org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO workload_retired_keys(org_id,kid,jwk,expires_at)
                SELECT org_id,kid,jwk,now()+interval '10 minutes' FROM workload_signers WHERE org_id=$1")
                .bind(self.org).execute(&mut *tx).await?;
        } else {
            ensure!(rotate_by.is_some(), "workload key not provisioned");
        }
        let kid = Uuid::new_v4();
        let der =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .map_err(|_| anyhow!("signing key generation failed"))?;
        let signer = WorkloadIssuer::new(self.issuer.clone(), kid.to_string(), der.as_ref())?;
        let mut secret = format!("wag:{}:{kid}:", self.issuer).into_bytes();
        secret.extend_from_slice(der.as_ref());
        let cipher = self.encryption.encrypt(&secret)?;
        sqlx::query("INSERT INTO workload_signers(org_id,issuer,kid,key_encrypted,jwk) VALUES ($1,$2,$3,$4,$5)
            ON CONFLICT(org_id) DO UPDATE SET kid=$3,key_encrypted=$4,jwk=$5,rotated_at=now()")
            .bind(self.org).bind(&self.issuer).bind(kid).bind(cipher).bind(json!(signer.public_jwk())).execute(&mut *tx).await?;
        self.log(
            &mut tx,
            "key_created",
            Event {
                user: rotate_by,
                ..Default::default()
            },
        )
        .await?;
        everruns_durable::commit_transaction(tx).await?;
        Ok(Arc::new(signer))
    }

    pub(super) async fn approved(&self, agent: &str) -> Result<Option<Rule>> {
        let policy: Option<sqlx::types::Json<Rule>> =
            sqlx::query_scalar("SELECT policy FROM workload_bindings WHERE org_id=$1 AND agent=$2")
                .bind(self.org)
                .bind(agent)
                .fetch_optional(&self.pool)
                .await?;
        Ok(policy.map(|p| p.0))
    }

    pub(super) async fn change(
        &self,
        agent: AgentId,
        rule: Option<&Rule>,
        user: Uuid,
    ) -> Result<()> {
        let mut tx = everruns_durable::begin_transaction(&self.pool).await?;
        let event = if let Some(r) = rule {
            ensure!(agent == r.agent, "invalid binding");
            // Create only. Replacing authority requires an explicit revocation.
            sqlx::query("INSERT INTO workload_bindings(org_id,agent,policy) VALUES ($1,$2,$3)")
                .bind(self.org)
                .bind(agent.to_string())
                .bind(json!(r))
                .execute(&mut *tx)
                .await?;
            "approved"
        } else {
            sqlx::query(
                "DELETE FROM workload_bindings WHERE org_id=$1 AND agent=$2 RETURNING agent",
            )
            .bind(self.org)
            .bind(agent.to_string())
            .fetch_one(&mut *tx)
            .await?;
            "revoked"
        };
        self.log(
            &mut tx,
            event,
            Event {
                agent: Some(agent.to_string()),
                revision: rule.map(|r| r.revision),
                user: Some(user),
                ..Default::default()
            },
        )
        .await?;
        everruns_durable::commit_transaction(tx).await?;
        Ok(())
    }
}
