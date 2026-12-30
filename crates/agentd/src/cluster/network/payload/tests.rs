use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::body::{Body, Bytes};
use axum::http::{Method, header};
use axum::routing::{get, post};
use tokio::sync::mpsc;
use tower::ServiceExt;

#[derive(Clone)]
struct Fixture {
    slots: Arc<Semaphore>,
    release: Arc<Semaphore>,
    entered: mpsc::UnboundedSender<()>,
    node: Weak<Lifetime>,
}

async fn admission(State(state): State<Fixture>, request: Request, next: Next) -> Response {
    admit_weak(state.slots, state.node, request, next).await
}

struct Lifetime(Arc<AtomicBool>);
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

async fn held(
    State(state): State<Fixture>,
    axum::Extension(ticket): axum::Extension<Ticket<Lifetime>>,
    axum::Json(_body): axum::Json<serde_json::Value>,
) -> Response {
    dispatch(ticket, async move {
        state.entered.send(()).unwrap();
        state.release.acquire().await.unwrap().forget();
        StatusCode::NO_CONTENT.into_response()
    })
    .await
}

fn fixture() -> (
    axum::Router,
    Fixture,
    mpsc::UnboundedReceiver<()>,
    AdmissionOwner,
    Arc<Lifetime>,
) {
    let (entered, received) = mpsc::unbounded_channel();
    let node = Arc::new(Lifetime(Arc::new(AtomicBool::new(false))));
    let state = Fixture {
        slots: Arc::new(Semaphore::new(SLOTS)),
        release: Arc::new(Semaphore::new(0)),
        entered,
        node: Arc::downgrade(&node),
    };
    let bulk = axum::Router::new()
        .route("/raft/append", post(held))
        .route("/raft/snapshot", post(held))
        .route("/raft/custody-v1/append", post(held))
        .route("/raft/custody-v1/snapshot", post(held))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            admission,
        ));
    let app = axum::Router::new()
        .merge(bulk)
        .route("/raft/vote", post(|| async { StatusCode::OK }))
        .route("/raft/protocol", get(|| async { StatusCode::OK }))
        .with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(
            state.slots.clone(),
            running,
        ));
    let owner = AdmissionOwner(state.slots.clone());
    (app, state, received, owner, node)
}

fn request(path: &str, body: Body) -> Request {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .unwrap()
}

fn unread_body(polled: Arc<AtomicUsize>) -> Body {
    Body::from_stream(futures::stream::once(async move {
        polled.fetch_add(1, Ordering::SeqCst);
        Ok::<_, std::io::Error>(Bytes::from_static(b"{}"))
    }))
}

async fn entered(received: &mut mpsc::UnboundedReceiver<()>) {
    tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
        .await
        .unwrap()
        .unwrap();
}

async fn refused_without_read(app: &axum::Router, path: &str) {
    let polled = Arc::new(AtomicUsize::new(0));
    let response = app
        .clone()
        .oneshot(request(path, unread_body(polled.clone())))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(polled.load(Ordering::SeqCst), 0);
}

async fn controls_available(app: &axum::Router) {
    let vote = app
        .clone()
        .oneshot(request("/raft/vote", Body::empty()))
        .await
        .unwrap();
    assert_eq!(vote.status(), StatusCode::OK);
    let protocol = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/raft/protocol")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(protocol.status(), StatusCode::OK);
}

#[tokio::test]
async fn two_admitted_appends_refuse_excess_bodies_and_leave_votes_available() {
    let (app, state, mut received, _owner, _node) = fixture();
    let first = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/append", Body::from("{}"))),
    );
    entered(&mut received).await;
    refused_without_read(&app, "/raft/snapshot").await;
    let second = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/append", Body::from("{}"))),
    );
    entered(&mut received).await;
    refused_without_read(&app, "/raft/append").await;
    refused_without_read(&app, "/raft/snapshot").await;
    controls_available(&app).await;
    state.release.add_permits(2);
    assert_eq!(
        first.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        second.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
    state.release.add_permits(1);
    assert_eq!(
        app.oneshot(request("/raft/snapshot", Body::from("{}")))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn snapshot_is_exclusive_with_both_append_and_snapshot_work() {
    let (app, state, mut received, _owner, _node) = fixture();
    let snapshot = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/snapshot", Body::from("{}"))),
    );
    entered(&mut received).await;
    refused_without_read(&app, "/raft/append").await;
    refused_without_read(&app, "/raft/snapshot").await;
    controls_available(&app).await;
    state.release.add_permits(1);
    assert_eq!(
        snapshot.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn disconnect_does_not_release_admission_or_owner_before_rpc_completion() {
    let (app, state, mut received, _owner, _node) = fixture();
    let first = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/append", Body::from("{}"))),
    );
    entered(&mut received).await;
    let second = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/append", Body::from("{}"))),
    );
    entered(&mut received).await;
    assert_eq!(state.node.strong_count(), 3);
    first.abort();
    second.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert!(second.await.unwrap_err().is_cancelled());
    assert_eq!(state.node.strong_count(), 3);
    refused_without_read(&app, "/raft/append").await;
    refused_without_read(&app, "/raft/snapshot").await;
    controls_available(&app).await;
    state.release.add_permits(2);
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while state.slots.available_permits() != SLOTS {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    state.release.add_permits(1);
    assert_eq!(
        app.oneshot(request("/raft/snapshot", Body::from("{}")))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn serving_owner_drop_closes_ingress_without_cancelling_admitted_work() {
    let (app, state, mut received, owner, _node) = fixture();
    let running = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/append", Body::from("{}"))),
    );
    entered(&mut received).await;
    drop(owner);
    refused_without_read(&app, "/raft/append").await;
    refused_without_read(&app, "/raft/snapshot").await;
    let vote = app
        .clone()
        .oneshot(request("/raft/vote", Body::empty()))
        .await
        .unwrap();
    assert_eq!(vote.status(), StatusCode::SERVICE_UNAVAILABLE);
    let protocol = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/raft/protocol")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(protocol.status(), StatusCode::SERVICE_UNAVAILABLE);
    state.release.add_permits(1);
    assert_eq!(
        running.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
    refused_without_read(&app, "/raft/append").await;
}

#[tokio::test]
async fn extractor_error_returns_admission_for_the_next_valid_request() {
    let (app, state, _received, _owner, _node) = fixture();
    let invalid = app
        .clone()
        .oneshot(request("/raft/snapshot", Body::from("{")))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    state.release.add_permits(1);
    assert_eq!(
        app.oneshot(request("/raft/snapshot", Body::from("{}")))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
}

fn pending_body() -> (
    Body,
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (poll, polled) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let body = Body::from_stream(futures::stream::once(async move {
        let _ = poll.send(());
        let _ = released.await;
        Ok::<_, std::io::Error>(Bytes::from_static(b"{}"))
    }));
    (body, polled, release)
}

#[tokio::test]
async fn pending_body_cannot_pin_node_owner_or_dispatch_after_serving_owner_stop() {
    let (app, state, mut received, owner, node) = fixture();
    let died = node.0.clone();
    let (body, polled, release) = pending_body();
    let reader = tokio::spawn(app.oneshot(request("/raft/snapshot", body)));
    tokio::time::timeout(std::time::Duration::from_secs(2), polled)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        state.node.strong_count(),
        1,
        "body parsing has no strong node reference"
    );
    drop(owner);
    drop(node);
    assert!(
        died.load(Ordering::SeqCst),
        "pending body must not retain node/runtime ownership"
    );
    assert!(state.node.upgrade().is_none());
    release.send(()).unwrap();
    assert_eq!(
        reader.await.unwrap().unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(
        received.try_recv().is_err(),
        "no Raft worker was dispatched"
    );
    assert_eq!(state.slots.available_permits(), SLOTS);
}

#[tokio::test]
async fn cancelling_pending_body_releases_admission_without_spawning_rpc_worker() {
    let (app, state, mut received, _owner, _node) = fixture();
    let (body, polled, _release) = pending_body();
    let reader = tokio::spawn(app.clone().oneshot(request("/raft/snapshot", body)));
    tokio::time::timeout(std::time::Duration::from_secs(2), polled)
        .await
        .unwrap()
        .unwrap();
    refused_without_read(&app, "/raft/append").await;
    assert_eq!(state.node.strong_count(), 1);
    reader.abort();
    assert!(reader.await.unwrap_err().is_cancelled());
    assert_eq!(state.slots.available_permits(), SLOTS);
    assert!(received.try_recv().is_err());
    state.release.add_permits(1);
    assert_eq!(
        app.oneshot(request("/raft/snapshot", Body::from("{}")))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn parsed_body_cannot_dispatch_after_stop_while_another_owner_keeps_node_alive() {
    let (app, state, mut received, owner, _node) = fixture();
    let (body, polled, release) = pending_body();
    let reader = tokio::spawn(app.oneshot(request("/raft/append", body)));
    tokio::time::timeout(std::time::Duration::from_secs(2), polled)
        .await
        .unwrap()
        .unwrap();
    drop(owner);
    assert!(state.node.upgrade().is_some());
    release.send(()).unwrap();
    assert_eq!(
        reader.await.unwrap().unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(
        received.try_recv().is_err(),
        "closed owner must fence dispatch, even with a live Node"
    );
}

#[tokio::test]
async fn versioned_snapshot_still_owns_both_bulk_slots() {
    let (app, state, mut received, _owner, _node) = fixture();
    let snapshot = tokio::spawn(
        app.clone()
            .oneshot(request("/raft/custody-v1/snapshot", Body::from("{}"))),
    );
    entered(&mut received).await;
    assert_eq!(state.slots.available_permits(), 0);
    refused_without_read(&app, "/raft/custody-v1/append").await;
    refused_without_read(&app, "/raft/custody-v1/snapshot").await;
    controls_available(&app).await;
    state.release.add_permits(1);
    assert_eq!(
        snapshot.await.unwrap().unwrap().status(),
        StatusCode::NO_CONTENT
    );
}
