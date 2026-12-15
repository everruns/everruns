//! Data-plane link credentials and cryptographic organization ownership.
//!
//! A legacy environment link can name only one registered plane. Registered
//! credentials bind their token and signing key to one row; neither JWT claims
//! nor a requested organization can select some other plane's authority.

use anyhow::{Context, Result, anyhow, ensure};
use base64::Engine as _;
use everruns_contracts::dataplane_seal as seal;
use everruns_contracts::runtime::capabilities::injected::SessionTokenClaims;
use everruns_core::mcp::session_token::{SessionTokenSigner, SessionTokenVerifier};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{ControlPlane, Link, org_internal};
use crate::storage::DpLinkCredentialsRow;

/// Operator input on stdin, never in command arguments or logs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialInput {
    pub dp_key: String,
    pub token: String,
}

fn signing_jwks(key: &seal::Key) -> Result<Value> {
    Ok(
        SessionTokenSigner::from_pkcs8(
            seal::SESSION_TOKEN_ISSUER,
            &seal::session_token_pkcs8(key),
        )?
        .jwks(),
    )
}

fn signing_key_id(jwks: &Value) -> Result<&str> {
    jwks["keys"][0]["kid"]
        .as_str()
        .ok_or_else(|| anyhow!("missing data-plane signing key id"))
}

fn same_secret(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

async fn guard_legacy_adoption(
    cp: &ControlPlane,
    id: &str,
    key: &seal::Key,
    token: &str,
) -> Result<()> {
    let reuses_global = cp.link.dp_key.as_ref() == Some(key)
        || cp
            .link
            .token
            .as_deref()
            .is_some_and(|global| same_secret(token, global));
    if !reuses_global {
        return Ok(());
    }
    let mut owners = Vec::new();
    if let Some(global) = cp.link.dp_key {
        let jwks = signing_jwks(&global)?;
        if let Some(owner) = cp
            .db
            .dp_link_signing_key_owner(signing_key_id(&jwks)?)
            .await?
        {
            owners.push(owner);
        }
    }
    if let Some(global) = cp.link.token.as_deref()
        && let Some(owner) = cp
            .db
            .dp_link_token_owner(&Sha256::digest(global.as_bytes()))
            .await?
    {
        owners.push(owner);
    }
    if owners.is_empty() {
        let planes = cp.db.dp_link_plane_ids().await?;
        ensure!(
            planes.len() == 1 && planes[0] == id,
            "environment credentials can be adopted only by the sole registered plane; use fresh per-plane credentials"
        );
    } else {
        ensure!(
            owners.iter().all(|owner| owner == id),
            "environment credentials are already bound to another data plane"
        );
    }
    Ok(())
}

/// Store only encrypted private material and public verification metadata.
pub async fn configure(cp: &ControlPlane, id: &str, input: CredentialInput) -> Result<()> {
    ensure!(
        !input.token.is_empty()
            && input.token.len() <= 4096
            && input.token.bytes().all(|byte| byte.is_ascii_graphic()),
        "the link token must be 1 to 4096 visible ASCII bytes without whitespace"
    );
    let key =
        seal::key_from_base64(&input.dp_key).map_err(|_| anyhow!("invalid data-plane key"))?;
    guard_legacy_adoption(cp, id, &key, &input.token).await?;
    let jwks = signing_jwks(&key)?;
    let signing_key_id = signing_key_id(&jwks)?.to_string();
    let encryption = cp.encryption()?;
    let row = DpLinkCredentialsRow {
        data_plane_id: id.to_string(),
        wrapping_key_encrypted: encryption.encrypt(&key)?,
        token_encrypted: encryption.encrypt_string(&input.token)?,
        token_sha256: Sha256::digest(input.token.as_bytes()).to_vec(),
        signing_key_id,
        signing_jwks: jwks,
    };
    cp.db.dp_put_link_credentials(&row).await
}

/// Bind the lone legacy authority before its name changes. Existing aliases
/// already resolve to their owner and can finish the documented live rename.
pub async fn prepare_rename(cp: &ControlPlane, from: &str, to: &str) -> Result<()> {
    let source = cp.db.dp_link_credentials(from).await?;
    if let Some(target) = cp.db.dp_link_credentials(to).await? {
        ensure!(
            source
                .as_ref()
                .is_some_and(|source| source.data_plane_id == target.data_plane_id),
            "the target data plane already has different credentials"
        );
    }
    if source.is_none() {
        let link = link_for(cp, from).await?;
        configure(
            cp,
            from,
            CredentialInput {
                dp_key: base64::engine::general_purpose::STANDARD.encode(
                    link.dp_key.ok_or_else(|| {
                        anyhow!("configure the legacy wrapping key before renaming")
                    })?,
                ),
                token: link
                    .token
                    .ok_or_else(|| anyhow!("configure the legacy link token before renaming"))?,
            },
        )
        .await?;
    }
    Ok(())
}

/// Old and new names are equivalent only through an explicit rename alias.
pub async fn same_plane(cp: &ControlPlane, authenticated: &str, reported: &str) -> Result<bool> {
    if authenticated == reported {
        return Ok(true);
    }
    Ok(cp
        .db
        .dp_link_credentials(reported)
        .await?
        .is_some_and(|row| row.data_plane_id == authenticated))
}

/// The old environment link is only a single-plane bootstrap. Once any
/// explicit credentials exist it cannot silently attach to another row.
/// "Single" counts the planes holding live placements, so a renamed plane's
/// kept former row (or a registered plane with no organizations) does not
/// make the hosted plane ambiguous.
async fn legacy_plane(cp: &ControlPlane) -> Result<Option<String>> {
    if cp.db.dp_has_link_credentials().await? {
        return Ok(None);
    }
    let candidates = cp.db.dp_link_plane_ids().await?;
    let [plane] = candidates.as_slice() else {
        return Ok(None);
    };
    Ok(Some(plane.clone()))
}

/// Resolve outbound configuration for exactly the addressed plane.
pub async fn link_for(cp: &ControlPlane, id: &str) -> Result<Link> {
    if let Some(row) = cp.db.dp_link_credentials(id).await? {
        let encryption = cp.encryption()?;
        let key: seal::Key = encryption
            .decrypt(&row.wrapping_key_encrypted)?
            .try_into()
            .map_err(|_| anyhow!("invalid stored data-plane key"))?;
        let token = encryption.decrypt_to_string(&row.token_encrypted)?;
        return Ok(Link {
            dp_key: Some(key),
            token: Some(token),
        });
    }
    ensure!(
        legacy_plane(cp).await?.as_deref() == Some(id),
        "data plane {id} needs its own link credentials; configure them before enabling it"
    );
    Ok(cp.link.clone())
}

/// Resolve the authenticated transport identity. A shared token cannot claim
/// a different plane in a feed body or organization path.
pub async fn token_plane(cp: &ControlPlane, token: &str) -> Result<Option<String>> {
    if token.is_empty() || token.len() > 4096 {
        return Ok(None);
    }
    if let Some(owner) = cp
        .db
        .dp_link_token_owner(&Sha256::digest(token.as_bytes()))
        .await?
    {
        return Ok(Some(owner));
    }
    if cp
        .link
        .token
        .as_deref()
        .is_some_and(|expected| same_secret(token, expected))
    {
        return legacy_plane(cp).await;
    }
    Ok(None)
}

/// Discovery reveals only feature names and may run before org placement.
pub async fn known_token(cp: &ControlPlane, token: &str) -> Result<bool> {
    if token.is_empty() || token.len() > 4096 {
        return Ok(false);
    }
    if cp
        .link
        .token
        .as_deref()
        .is_some_and(|expected| same_secret(token, expected))
    {
        return Ok(true);
    }
    Ok(cp
        .db
        .dp_link_token_owner(&Sha256::digest(token.as_bytes()))
        .await?
        .is_some())
}

/// Unverified routing hint only. No claim is used for authorization or passed
/// to a service before the expected organization's own key verifies the JWT.
#[derive(Deserialize)]
struct RoutingHint {
    grp: Option<String>,
}

// THREAT[TM-TENANT-028]: only the placed organization's key can authorize a call.
pub async fn verify_session(
    cp: &ControlPlane,
    token: &str,
    audience: &str,
    capability: &str,
) -> Result<SessionTokenClaims> {
    ensure!(token.len() <= 16 * 1024, "session token too large");
    let hint = jsonwebtoken::dangerous::insecure_decode::<RoutingHint>(token)
        .context("invalid session token routing hint")?
        .claims;
    let group = hint
        .grp
        .ok_or_else(|| anyhow!("session token has no organization"))?;
    let org_id = org_internal(&group).ok_or_else(|| anyhow!("invalid session organization"))?;
    let org = cp
        .db
        .dp_org(org_id)
        .await?
        .ok_or_else(|| anyhow!("session organization is not on a data plane"))?;
    let jwks = if let Some(row) = cp.db.dp_link_credentials(&org.data_plane_id).await? {
        row.signing_jwks
    } else {
        ensure!(
            legacy_plane(cp).await?.as_deref() == Some(org.data_plane_id.as_str()),
            "organization has no unambiguous data-plane signing authority"
        );
        signing_jwks(
            &cp.link
                .dp_key
                .ok_or_else(|| anyhow!("no legacy signing key"))?,
        )?
    };
    let verifier =
        SessionTokenVerifier::from_jwks(&jwks, vec![seal::SESSION_TOKEN_ISSUER.to_string()])?;
    let claims = verifier.verify(token, audience, capability)?;
    ensure!(
        claims.grp.as_deref() == Some(group.as_str()),
        "session organization changed while verifying"
    );
    Ok(claims)
}
