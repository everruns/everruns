//! Existing sessions keep durable declarations across a fleet rollout. Refresh
//! those bindings once, after capability negotiation, from CP-owned records.
use super::ControlPlane;
use everruns_contracts::error_causes::WithCauses as _;
use futures::{StreamExt, stream};
use std::time::Duration;
async fn refresh_due(cp: &ControlPlane) -> anyhow::Result<()> {
    // Four waves keep every claimed job immediately runnable under its
    // 90-second lease, bounding a pass to16 rows and four live workers.
    for _ in 0..4 {
        let jobs = cp.db.dp_claim_runtime_refresh(4).await?;
        if jobs.is_empty() {
            break;
        }
        stream::iter(jobs).for_each_concurrent(4,|job|async move {
        let result=tokio::time::timeout(Duration::from_secs(30),async {
            let plane=super::for_org(cp,job.org_id).await?;
            anyhow::ensure!(plane.id()==Some(job.data_plane_id.as_str()),"runtime refresh placement changed");
            anyhow::ensure!(plane.supports_injected_runtime().await?,"runtime refresh awaits finalized fleet support");
            let session=job.session_id.parse()?;
            super::sessions::redefine(cp,job.org_id,session).await?;
            Ok::<_,anyhow::Error>(())
        }).await.map_err(|_|anyhow::anyhow!("runtime definition refresh timed out")).and_then(|result|result);
        let error=result.err().map(|error|format!("{error:#}"));
        if let Err(error)=cp.db.dp_finish_runtime_refresh(&job,error.as_deref()).await {
            tracing::warn!(session=%job.session_id,error = %error.with_causes(),"runtime refresh receipt was not saved");
        }
    }).await;
    }
    Ok(())
}

/// Separate from config delivery: slow refreshes never hold its urgent outbox.
pub(super) async fn run(cp: ControlPlane) {
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if let Err(error) = refresh_due(&cp).await {
            tracing::warn!(error = %error.with_causes(),"data plane runtime definitions not refreshed");
        }
    }
}
