//! One-way projection opt-in; legacy writes continue until a modern CP is proven.
use crate::node::{Node, now_ms};
use crate::state::Command;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::SessionId;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn sessions(command: &Command, out: &mut Vec<SessionId>) {
    match command {
        Command::Platform {
            session,
            action: crate::platform::Op::Records(op),
            ..
        } if crate::state::mutable_projection::mirrors(op) => out.push(*session),
        Command::Batch { commands } | Command::Chain { commands } => {
            for command in commands {
                sessions(command, out);
            }
        }
        _ => {}
    }
}
pub(crate) fn enabling(command: &Command) -> bool {
    match command {
        Command::EnableMutableProjection { .. } => true,
        Command::Batch { commands } | Command::Chain { commands } => commands.iter().any(enabling),
        _ => false,
    }
}
fn cleanup_only(command: &Command) -> bool {
    match command {
        Command::Platform {
            action: crate::platform::Op::Records(op),
            ..
        } => crate::state::mutable_recovery::cleanup(op),
        Command::Batch { commands } | Command::Chain { commands } => {
            !commands.is_empty() && commands.iter().all(cleanup_only)
        }
        _ => false,
    }
}
impl Node {
    /// The endpoint itself is the downgrade fence. A legacy CP may report
    /// baseline capabilities, but cannot acknowledge this method/path.
    async fn probe_mutable_cp(&self) -> anyhow::Result<bool> {
        if self.control.mutable_ready.load(Ordering::Acquire) {
            return Ok(true);
        }
        let Some(cp) = self.cfg.control_plane.as_ref() else {
            return Ok(false);
        };
        let Ok(mut last) = self.control.mutable_probe.try_lock() else {
            return Ok(false);
        };
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(30)) {
            return Ok(false);
        }
        *last = Some(Instant::now());
        let request = self
            .http
            .get(format!("{}{}", cp.url, crate::dp::FEED_MUTABLE_PATH));
        let request = match &cp.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        };
        let mut reply = request.timeout(Duration::from_secs(5)).send().await?;
        if reply.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        reply = reply.error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await? {
            anyhow::ensure!(
                body.len().saturating_add(chunk.len()) <= 64 << 10,
                "mutable capabilities exceed bound"
            );
            body.extend_from_slice(&chunk);
        }
        let features: crate::dp::LinkCapabilities = serde_json::from_slice(&body)?;
        let ready = features.supports(crate::dp::FEED_MUTABLE)
            && features.supports(crate::dp::FEED_MUTABLE_RECOVERY);
        if ready {
            self.control.mutable_ready.store(true, Ordering::Release);
        }
        Ok(ready)
    }
    pub(crate) async fn maybe_enable_mutable(&self, command: &Command) -> anyhow::Result<()> {
        let active = self.shared.state.read().active_protocol_version();
        if active < 4 {
            return Ok(());
        }
        if enabling(command) {
            anyhow::ensure!(
                self.probe_mutable_cp().await?,
                "mutable projection consumer has not opted in"
            );
            return Ok(());
        }
        // Shrinking/cleanup must remain available when an oversized legacy
        // catalog cannot yet establish its first authorized baseline.
        if cleanup_only(command) {
            return Ok(());
        }
        if !crate::state::mutable_projection::requests_mutable(command) {
            return Ok(());
        }
        let mut ids = Vec::new();
        sessions(command, &mut ids);
        ids.sort_unstable_by_key(|id| id.uuid());
        ids.dedup();
        if self.cfg.control_plane.is_some() {
            for &id in &ids {
                let blocked = self
                    .shared
                    .state
                    .read()
                    .sessions
                    .get(&id)
                    .is_some_and(crate::state::mutable_recovery::blocked);
                if blocked {
                    self.reconcile_mutable_session(id).await?;
                }
            }
        }
        let pending: Vec<_> = {
            let state = self.shared.state.read();
            ids.into_iter()
                .filter_map(|id| {
                    state
                        .sessions
                        .get(&id)
                        .filter(|s| s.tenant.is_some() && !s.mutable_projection)
                        .map(|s| (id, s.generation, s.branch, s.mutation_revision))
                })
                .collect()
        };
        if pending.is_empty() || self.cfg.control_plane.is_none() {
            return Ok(());
        }
        let ready = match self.probe_mutable_cp().await {
            Ok(ready) => ready,
            Err(error) => {
                tracing::warn!(error = %error.with_causes(),"mutable projection opt-in unavailable; retaining legacy mode");
                false
            }
        };
        if !ready {
            return Ok(());
        }
        for (session, generation, branch, revision) in pending {
            let (response, _) = Box::pin(self.propose(Command::EnableMutableProjection {
                session,
                expected_generation: generation,
                expected_branch: branch,
                expected_revision: revision,
                now_ms: now_ms(),
            }))
            .await?;
            if !matches!(
                response,
                crate::state::Response::Ok | crate::state::Response::Duplicate
            ) {
                tracing::warn!(?response,%session,"mutable opt-in deferred; legacy session can reduce its catalog and retry");
            }
        }
        let mut ids = Vec::new();
        sessions(command, &mut ids);
        ids.sort_unstable_by_key(|id| id.uuid());
        ids.dedup();
        for id in ids {
            if self
                .shared
                .state
                .read()
                .sessions
                .get(&id)
                .is_some_and(crate::state::mutable_recovery::blocked)
            {
                self.reconcile_mutable_session(id).await?;
            }
        }
        Ok(())
    }
}

impl Node {
    pub(crate) async fn reconcile_mutable_session(&self, session: SessionId) -> anyhow::Result<()> {
        let Some(cp) = self.cfg.control_plane.as_ref() else {
            return Ok(());
        };
        let authority = {
            let state = self.shared.state.read();
            let Some(s) = state.sessions.get(&session) else {
                return Ok(());
            };
            crate::state::mutable_recovery::authority(s, session, state.incarnation)
                .ok_or_else(|| anyhow::anyhow!("recovery needs an org"))?
        };
        cp.post(&self.http, crate::dp::MUTABLE_RECONCILE_PATH)
            .json(&authority)
            .timeout(Duration::from_secs(15))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
    pub(crate) async fn mutable_recovery_loop(self: std::sync::Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let mut after = None;
        loop {
            tick.tick().await;
            if !self.is_leader() {
                after = None;
                continue;
            }
            let ids = {
                let state = self.shared.state.read();
                if state.active_protocol_version() < 4 {
                    continue;
                }
                state.schedule_inventory.mutable_pending_page(after)
            };
            if ids.is_empty() {
                after = None;
                continue;
            }
            for id in ids {
                after = Some(id);
                if !self.is_leader() {
                    break;
                }
                if let Err(error) = self.reconcile_mutable_session(id).await {
                    tracing::debug!(%id,error = %error.with_causes(),"mutable branch reauthorization pending");
                }
            }
        }
    }
}
