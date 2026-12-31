//! Admit decoded Raft bulk requests before reading their bodies.

use std::future::Future;
use std::sync::{Arc, Weak};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use everruns_contracts::error_causes::WithCauses as _;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

// One leader normally sends one append stream to a follower. A second slot
// permits one overdue retry without accumulating all timed-out requests.
// A 16 MiB snapshot chunk owns both slots, including during installation.
const SLOTS: usize = 2;

#[derive(Clone)]
pub(super) struct Admission {
    pub(super) slots: Arc<Semaphore>,
    node: Weak<crate::node::Node>,
}

/// Closes new ingress and pre-dispatch work when the serving owner stops.
#[must_use = "retain this guard until the node stops serving Raft"]
pub struct AdmissionOwner(Arc<Semaphore>);

impl Drop for AdmissionOwner {
    fn drop(&mut self) {
        self.0.close();
    }
}

pub(super) struct Ticket<O = crate::node::Node> {
    permit: Arc<OwnedSemaphorePermit>,
    node: Weak<O>,
}

impl<O> Clone for Ticket<O> {
    fn clone(&self) -> Self {
        Self {
            permit: self.permit.clone(),
            node: self.node.clone(),
        }
    }
}

pub(super) fn new(node: &Arc<crate::node::Node>) -> (Admission, AdmissionOwner) {
    let slots = Arc::new(Semaphore::new(SLOTS));
    (
        Admission {
            slots: slots.clone(),
            node: Arc::downgrade(node),
        },
        AdmissionOwner(slots),
    )
}

// Unlike bulk exhaustion, serving-owner closure fences every new Raft RPC.
pub(super) async fn running(
    State(slots): State<Arc<Semaphore>>,
    request: Request,
    next: Next,
) -> Response {
    if slots.is_closed() {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    } else {
        next.run(request).await
    }
}

pub(super) async fn admit(
    State(admission): State<Admission>,
    request: Request,
    next: Next,
) -> Response {
    admit_weak(admission.slots, admission.node, request, next).await
}

async fn admit_weak<O: Send + Sync + 'static>(
    slots: Arc<Semaphore>,
    node: Weak<O>,
    mut request: Request,
    next: Next,
) -> Response {
    let weight = if matches!(
        request.uri().path(),
        "/raft/snapshot" | "/raft/custody-v1/snapshot"
    ) {
        2
    } else {
        1
    };
    // THREAT[TM-DOS-065]: bound retry work before decoding bulk payloads.
    let Ok(permit) = slots.try_acquire_many_owned(weight) else {
        // Do not poll or materialize a refused body or queue another waiter.
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let ticket = Ticket {
        permit: Arc::new(permit),
        node,
    };
    request.extensions_mut().insert(ticket.clone());
    // Body reading/extraction stays in the cancellable HTTP future. A peer
    // stalled in its body must never pin Node -> Raft runtime -> reader.
    let response = next.run(request).await;
    drop(ticket);
    response
}

// Called by handlers only AFTER all body extraction and validation completes.
// The generic owner also lets tests exercise the exact lifetime boundary.
pub(super) async fn dispatch<O, F>(ticket: Ticket<O>, rpc: F) -> Response
where
    O: Send + Sync + 'static,
    F: Future<Output = Response> + Send + 'static,
{
    if ticket.permit.semaphore().is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some(node) = ticket.node.upgrade() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // OpenRaft can own the RPC after its HTTP waiter disconnects. Only the
    // parsed RPC is detached: hold its ticket and actual Node/WAL until
    // Raft completes and its response is generated. Standalone runtime
    // teardown still joins blocking writes before releasing its data lease.
    match tokio::spawn(async move {
        let response = rpc.await;
        drop(ticket);
        drop(node);
        response
    })
    .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(error = %error.with_causes(), "raft request task failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
mod tests;
