//! Independent per-session reconciliation. Network probes never hold the org
//! placement/core lane or monetary transaction lock.
use super::ControlPlane;
use everruns_contracts::dataplane::{MutableAuthority, MutableRecoveryStep, Record};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde_json::json;
pub(super) async fn boot(cp: &ControlPlane) -> anyhow::Result<String> {
    cp.db.dp_mutable_proof_boot().await
}
pub async fn reconcile(
    cp: &ControlPlane,
    org: i64,
    expected: Option<&MutableAuthority>,
) -> anyhow::Result<MutableAuthority> {
    let session = expected
        .ok_or_else(|| anyhow::anyhow!("mutable recovery needs a session"))?
        .session;
    reconcile_session(cp, org, session, expected).await
}
async fn reconcile_session(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    expected: Option<&MutableAuthority>,
) -> anyhow::Result<MutableAuthority> {
    anyhow::ensure!(
        !crate::storage::transaction::in_transaction(),
        "mutable probe must precede core transaction"
    );
    let proof_boot = boot(cp).await?;
    let ticket = EventId::new();
    anyhow::ensure!(
        cp.db
            .dp_begin_mutable_reconcile(org, session, &ticket.to_string())
            .await?,
        "mutable session reconciliation is already leased"
    );
    let result = async {
        // for_org uses registered placement and registered admin_url; a feed
        // record and an executor never supply a resolver or callback URL.
        let placed = cp
            .db
            .dp_org(org)
            .await?
            .ok_or_else(|| anyhow::anyhow!("org has no current registered plane"))?;
        let authority = fleet_call(cp, org, session, None).await?;
        anyhow::ensure!(
            authority.session == session && authority.org == super::org_public(org),
            "mutable authority owner mismatch"
        );
        if let Some(expected) = expected {
            anyhow::ensure!(
                authority.incarnation == expected.incarnation
                    && authority.generation == expected.generation
                    && authority.history_branch == expected.history_branch
                    && authority.revision == expected.revision,
                "mutable source marker changed before probe"
            );
        }
        let step = MutableRecoveryStep {
            authority: authority.clone(),
            request: ticket,
            activate: false,
        };
        let proof = fleet_call(cp, org, session, Some(&step)).await?;
        anyhow::ensure!(
            proof.incarnation == authority.incarnation
                && proof.generation == authority.generation
                && proof.history_branch == authority.history_branch
                && proof.revision == authority.revision
                && proof.pending,
            "mutable proof differs from current marker"
        );
        crate::storage::transaction::scope(
            &cp.db,
            async {
                anyhow::ensure!(
                    cp.db
                        .dp_commit_mutable_authority(
                            org,
                            session,
                            &ticket.to_string(),
                            &proof_boot,
                            &placed.data_plane_id,
                            &json!(authority)
                        )
                        .await?,
                    "mutable probe ticket expired or was replaced"
                );
                Ok::<_, anyhow::Error>(())
            },
            |error| error,
        )
        .await?;
        let activated = fleet_call(
            cp,
            org,
            session,
            Some(&MutableRecoveryStep {
                activate: true,
                ..step
            }),
        )
        .await?;
        anyhow::ensure!(
            !activated.pending && activated.history_branch == authority.history_branch,
            "mutable activation did not complete"
        );
        Ok(activated)
    }
    .await;
    // The token fence means a delayed owner cannot release a replacement's lease.
    cp.db
        .dp_finish_mutable_reconcile(org, session, &ticket.to_string())
        .await?;
    result
}
/// Called before monetary/core locks. Missing/restored CP authority is
/// automatically rebuilt from the current registered fleet, never this record.
pub(super) async fn preflight(cp: &ControlPlane, org: i64, record: &Record) -> anyhow::Result<()> {
    let (session, stamped) = match record {
        Record::SessionResource {
            session_id, stamp, ..
        }
        | Record::Lease {
            session_id, stamp, ..
        } => (session_id, stamp.is_some()),
        Record::MutableReset { session_id, .. } => (session_id, true),
        Record::Session {
            session_id,
            history_branch: Some(_),
            ..
        } => (session_id, true),
        _ => return Ok(()),
    };
    let session: SessionId = session.parse()?;
    if let Some(row) = cp.db.get_session_unscoped(session).await?
        && row.org_id == org
        && cp.db.get_session(org, session).await?.is_none()
    {
        return Ok(());
    }
    let proof_boot = boot(cp).await?;
    if cp
        .db
        .dp_mutable_authority(org, session)
        .await?
        .is_some_and(|(_, proof)| proof.as_deref() == Some(proof_boot.as_str()))
    {
        return Ok(());
    }
    if !stamped && !supports_recovery(cp, org, session).await? {
        // Previous decoders cannot emit projection epochs. Legacy processing
        // remains available until the registered fleet advertises recovery.
        return Ok(());
    }
    reconcile_session(cp, org, session, None).await?;
    Ok(())
}

async fn supports_recovery(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
) -> anyhow::Result<bool> {
    // This authenticated feature endpoint is independent of whether a given
    // session still exists. A deleted current owner must not look like an old
    // decoder and silently fall back to accepting legacy archive writes.
    let response = fleet_request(cp, org, session, None, true).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    let capabilities: everruns_contracts::dataplane::LinkCapabilities =
        response.error_for_status()?.json().await?;
    Ok(capabilities.supports(everruns_contracts::dataplane::FEED_MUTABLE_RECOVERY))
}
async fn fleet_call(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    step: Option<&MutableRecoveryStep>,
) -> anyhow::Result<MutableAuthority> {
    Ok(fleet_request(cp, org, session, step, false)
        .await?
        .error_for_status()?
        .json()
        .await?)
}
async fn fleet_request(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    step: Option<&MutableRecoveryStep>,
    capabilities: bool,
) -> anyhow::Result<reqwest::Response> {
    let placed = cp
        .db
        .dp_org(org)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org is no longer placed"))?;
    let row = cp
        .db
        .dp_data_plane(&placed.data_plane_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("data plane is not registered"))?;
    let link = super::credentials::link_for(cp, &placed.data_plane_id).await?;
    let key = link
        .dp_key
        .ok_or_else(|| anyhow::anyhow!("registered plane wrapping key is unavailable"))?;
    let public = super::org_public(org);
    let call = everruns_contracts::dataplane::MutableRecoveryCall {
        expires_unix_ms: chrono::Utc::now().timestamp_millis() + 15_000,
        step: step.cloned(),
    };
    let sealed = everruns_contracts::dataplane_seal::seal(
        &key,
        "mutable-recovery",
        &public,
        &format!("mutable-recovery/{session}"),
        1,
        &serde_json::to_vec(&call)?,
        everruns_contracts::dataplane_seal::random_nonce(),
    )?;
    let path = if capabilities {
        format!("/v1/namespaces/{public}/mutable-recovery-capabilities")
    } else {
        format!("/v1/namespaces/{public}/sessions/{session}/mutable-recovery")
    };
    let request = cp
        .http
        .post(format!("{}{path}", row.url))
        .json(&sealed)
        .timeout(std::time::Duration::from_secs(5));
    // The CP link credential and fleet credential may differ. Authorization
    // here is the org/session AEAD proof under the registered wrapping key.
    let request = match link.token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    Ok(request.send().await?)
}
