//! Session actor leases and journal reads behind the control plane's own
//! `WorkerAdapters`. The v1 turn loop that drove them is gone; the trait
//! slimming that removes them follows.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::worker_runtime::actor_lease_store::{
    ActorJournal, ActorLeaseRenewal, ActorLeaseStore, ActorRelease, ActorRenewal, DetachedCallKey,
    LeasedActor, SessionActorStore,
};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::{SessionId, TurnId};

use super::store_error;
use crate::services::EventService;
use crate::storage::{
    ActorLeaseRenewalItem, ActorLeaseRenewalOutcome, DEFAULT_ACTOR_LEASES_PER_ORG, StorageBackend,
};

fn fence_to_db(fence: u64) -> Result<i64> {
    i64::try_from(fence).map_err(|_| AgentLoopError::store(format!("fence {fence} out of range")))
}

/// [`ActorLeaseStore`] on this process's storage backend.
pub(super) struct DirectActorLeaseStore {
    pub(super) db: Arc<StorageBackend>,
    /// Where leases the control plane routes to the Engine are recorded.
    pub(super) engine_routes: Option<Arc<crate::worker_runtime::engine_sessions::EngineRoutes>>,
}

#[async_trait]
impl ActorLeaseStore for DirectActorLeaseStore {
    async fn lease_actors(
        &self,
        holder: &str,
        limit: u32,
        ttl: Duration,
        max_leased_per_org: Option<u32>,
    ) -> Result<Vec<LeasedActor>> {
        let max_per_org = max_leased_per_org
            .filter(|cap| *cap > 0)
            .map_or(DEFAULT_ACTOR_LEASES_PER_ORG, i64::from);
        let rows = self
            .db
            .lease_session_actors(holder, i64::from(limit), ttl, max_per_org)
            .await
            .map_err(|e| store_error(format!("Failed to lease actors: {e}")))?;
        rows.into_iter()
            .map(|row| {
                if row.engine
                    && let Some(routes) = &self.engine_routes
                    && let Ok(fence) = u64::try_from(row.fence)
                {
                    routes.route(row.session_id, fence);
                }
                Ok(LeasedActor {
                    session_id: row.session_id,
                    org_id: row.org_id,
                    fence: u64::try_from(row.fence)
                        .map_err(|_| store_error(format!("negative fence {}", row.fence)))?,
                    inbox_seq: row.inbox_seq,
                    cancel_inbox_seq: row.cancel_inbox_seq,
                    consumed_seq: row.consumed_seq,
                    next_input_seq: row.next_input_seq,
                    attempts: u32::try_from(row.attempts).unwrap_or(0),
                })
            })
            .collect()
    }

    async fn detach_tool_call(
        &self,
        call: &DetachedCallKey,
        turn_id: TurnId,
        holder: &str,
        fence: u64,
        ttl: Duration,
    ) -> Result<bool> {
        self.db
            .detach_tool_call(
                call.session_id,
                &call.tool_call_id,
                turn_id.uuid(),
                holder,
                fence_to_db(fence)?,
                ttl,
            )
            .await
            .map_err(|e| store_error(format!("Failed to detach tool call: {e}")))
    }

    async fn renew_detached_tool_calls(
        &self,
        holder: &str,
        ttl: Duration,
        calls: &[DetachedCallKey],
    ) -> Result<Vec<DetachedCallKey>> {
        let live = self
            .db
            .renew_detached_tool_calls(holder, ttl, &call_pairs(calls))
            .await
            .map_err(|e| store_error(format!("Failed to renew detached tool calls: {e}")))?;
        Ok(live
            .into_iter()
            .map(|(session_id, tool_call_id)| DetachedCallKey {
                session_id,
                tool_call_id,
            })
            .collect())
    }

    async fn complete_detached_tool_call(
        &self,
        call: &DetachedCallKey,
        holder: &str,
    ) -> Result<Option<bool>> {
        self.db
            .complete_detached_tool_call(call.session_id, &call.tool_call_id, holder)
            .await
            .map_err(|e| store_error(format!("Failed to complete detached tool call: {e}")))
    }

    async fn expire_detached_tool_calls(
        &self,
        holder: &str,
        calls: &[DetachedCallKey],
    ) -> Result<()> {
        self.db
            .expire_detached_tool_calls(holder, &call_pairs(calls))
            .await
            .map_err(|e| store_error(format!("Failed to expire detached tool calls: {e}")))
    }
}

fn call_pairs(calls: &[DetachedCallKey]) -> Vec<(SessionId, String)> {
    calls
        .iter()
        .map(|call| (call.session_id, call.tool_call_id.clone()))
        .collect()
}

#[async_trait]
impl SessionActorStore for DirectActorLeaseStore {
    async fn renew_actor_lease(
        &self,
        session_id: SessionId,
        holder: &str,
        fence: u64,
        ttl: Duration,
        consumed_seq: i64,
    ) -> Result<Option<ActorRenewal>> {
        let renewal = self
            .db
            .renew_session_actor_lease(session_id, holder, fence_to_db(fence)?, ttl, consumed_seq)
            .await
            .map_err(|e| store_error(format!("Failed to renew actor lease: {e}")))?;
        let Some(row) = renewal else {
            // Decision (EVE-1235): an actor row goes only with its session
            // (FK cascade), so a lease lost to a missing row is a deleted
            // session, which the runtime stops on quietly.
            let actor = self
                .db
                .get_session_actor(session_id)
                .await
                .map_err(|e| store_error(format!("Failed to renew actor lease: {e}")))?;
            return match actor {
                Some(_) => Ok(None),
                None => Err(AgentLoopError::session_not_found(session_id)),
            };
        };
        Ok(Some(ActorRenewal {
            inbox_seq: row.inbox_seq,
            cancel_inbox_seq: row.cancel_inbox_seq,
        }))
    }

    async fn renew_actor_leases(
        &self,
        holder: &str,
        ttl: Duration,
        leases: &[ActorLeaseRenewal],
    ) -> Result<Vec<Result<Option<ActorRenewal>>>> {
        let items = leases
            .iter()
            .map(|lease| {
                Ok(ActorLeaseRenewalItem {
                    session_id: lease.session_id,
                    fence: fence_to_db(lease.fence)?,
                    consumed_seq: lease.consumed_seq,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let outcomes = self
            .db
            .renew_session_actor_leases(holder, ttl, &items)
            .await
            .map_err(|e| store_error(format!("Failed to renew actor leases: {e}")))?;
        Ok(outcomes
            .into_iter()
            .zip(leases)
            .map(|(outcome, lease)| match outcome {
                ActorLeaseRenewalOutcome::Renewed(row) => Ok(Some(ActorRenewal {
                    inbox_seq: row.inbox_seq,
                    cancel_inbox_seq: row.cancel_inbox_seq,
                })),
                ActorLeaseRenewalOutcome::Lost => Ok(None),
                ActorLeaseRenewalOutcome::SessionGone => {
                    Err(AgentLoopError::session_not_found(lease.session_id))
                }
            })
            .collect())
    }

    async fn release_actor(
        &self,
        session_id: SessionId,
        holder: &str,
        fence: u64,
        consumed_inbox_seq: i64,
    ) -> Result<ActorRelease> {
        Ok(
            match self
                .db
                .release_session_actor(session_id, holder, fence_to_db(fence)?, consumed_inbox_seq)
                .await
                .map_err(|e| store_error(format!("Failed to release actor: {e}")))?
            {
                Some(still_runnable) => ActorRelease::Released { still_runnable },
                None => ActorRelease::LeaseLost,
            },
        )
    }

    async fn hand_off_actor(
        &self,
        session_id: SessionId,
        holder: &str,
        fence: u64,
        consumed_inbox_seq: i64,
    ) -> Result<Option<ActorRelease>> {
        Ok(Some(
            match self
                .db
                .hand_off_session_actor(session_id, holder, fence_to_db(fence)?, consumed_inbox_seq)
                .await
                .map_err(|e| store_error(format!("Failed to hand off actor: {e}")))?
            {
                Some(_) => ActorRelease::Released {
                    still_runnable: true,
                },
                None => ActorRelease::LeaseLost,
            },
        ))
    }

    async fn read_actor_journal(
        &self,
        session_id: SessionId,
        after_sequence: Option<i32>,
        limit: u32,
    ) -> Result<ActorJournal> {
        let journal = self
            .db
            .read_session_actor_journal(session_id, after_sequence, i64::from(limit))
            .await
            .map_err(|e| store_error(format!("Failed to read actor journal: {e}")))?;
        Ok(ActorJournal {
            events: journal
                .events
                .into_iter()
                .map(EventService::row_to_event)
                .collect(),
            has_more: journal.has_more,
            head_sequence: journal.head_sequence,
        })
    }
}

impl super::DirectWorkerAdapters {
    /// `WorkerAdapters::emit_events_fenced`: store `requests` only while
    /// `fence` is still the holder's live lease.
    pub(super) async fn emit_fenced(
        &self,
        requests: Vec<everruns_core::events::EventRequest>,
        fence: &crate::worker_runtime::ActorFence,
    ) -> Result<Option<everruns_core::events::Event>> {
        self.emit_fenced_all(requests, fence)
            .await
            .map(|events| events.into_iter().last())
    }

    /// [`Self::emit_fenced`], answering with every stored event.
    pub(super) async fn emit_fenced_all(
        &self,
        requests: Vec<everruns_core::events::EventRequest>,
        fence: &crate::worker_runtime::ActorFence,
    ) -> Result<Vec<everruns_core::events::Event>> {
        self.event_service
            .emit_batch_fenced_all(
                requests,
                crate::services::ActorAppendFence {
                    holder: &fence.holder,
                    fence: fence.fence_i64(),
                    detached_tool_call: fence.detached_tool_call_id.as_deref(),
                },
            )
            .await
            .map(|(_, events)| events)
            .map_err(|e| fenced_append_error(fence, e))
    }
}

/// A fenced append's failure as the worker sees it: a refused fence is the
/// lease-lost error the actor runtime stops on, anything else as an unfenced
/// append's failure (a deleted session is `SessionNotFound`, EVE-1235).
pub(crate) fn fenced_append_error(
    fence: &crate::worker_runtime::ActorFence,
    error: anyhow::Error,
) -> AgentLoopError {
    if let Some(rejected) = error.downcast_ref::<crate::storage::ActorLeaseFenceRejected>() {
        return crate::worker_runtime::actor_lease_lost(fence.session_id, rejected.to_string());
    }
    EventService::worker_emit_error(error)
}
