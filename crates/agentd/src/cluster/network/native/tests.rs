//! Synthetic local RPCs only: no sessions, model calls or production traffic.
use super::*;
use crate::cluster::network::{Peer, router_using};
use crate::node::{Node, NodeConfig};
use crate::store::Store;
use crate::types::{NodeId, Vote};
use axum::{
    body::Body,
    http::{Request, header},
};
use openraft::raft::VoteRequest;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

const AUTH: &str = "transport-fixture";

async fn node() -> (Arc<Node>, tempfile::TempDir) {
    let data = tempfile::tempdir().unwrap();
    let node = Node::start(
        NodeConfig {
            shard: 0,
            node_id: 1,
            members: BTreeMap::from([(1, "127.0.0.1:1".into())]),
            data_dir: data.path().to_path_buf(),
            store: Store::open("memory://").unwrap(),
            memory_budget: 1 << 30,
            memory_limit: 0,
            raft_port_offset: 0,
            unload_idle: None,
            max_turns_per_node: 64,
            pressure_turns: 1024,
            snapshot_every: 100_000,
            keep_log: 256,
            executors: Default::default(),
            control_plane: None,
            services: Default::default(),
        },
        Arc::new(crate::StandardHost::new()),
    )
    .await
    .unwrap();
    (node, data)
}

fn vote(term: u64, sender: NodeId) -> VoteRequest<NodeId> {
    VoteRequest {
        vote: Vote::new(term, sender),
        last_log_id: None,
    }
}

fn request(path: &str, sender: &CustodyOwner, target: &CustodyOwner, body: Body) -> Request<Body> {
    Request::post(path)
        .header(header::AUTHORIZATION, format!("Bearer {AUTH}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(SENDER, sender.token().encode().unwrap())
        .header(TARGET, target.token().encode().unwrap())
        .body(body)
        .unwrap()
}

fn unread(counter: Arc<AtomicUsize>) -> Body {
    Body::from_stream(futures::stream::once(async move {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok::<_, io::Error>(bytes::Bytes::from_static(b"{}"))
    }))
}

#[tokio::test]
async fn native_guard_rejects_legacy_wrong_target_and_bad_auth_before_body_or_raft() {
    let root = tempfile::tempdir().unwrap();
    let (server, caller) = crate::storage::custody::transport_test_actors(root.path()).await;
    let other = tempfile::tempdir().unwrap();
    let (foreign, _other) = crate::storage::custody::transport_test_actors(other.path()).await;
    let (node, _data) = node().await;
    let (app, _owner) = router_using(&node, Some(Arc::from(AUTH)), Some(server.clone()));
    let before = node.raft.metrics().borrow().current_term;
    let read = Arc::new(AtomicUsize::new(0));
    for (path, sender, target, bad_auth, expected) in [
        (
            "/raft/vote",
            &caller,
            &server,
            false,
            StatusCode::PRECONDITION_FAILED,
        ),
        (
            "/raft/custody-v1/vote",
            &caller,
            &caller,
            false,
            StatusCode::PRECONDITION_FAILED,
        ),
        (
            "/raft/custody-v1/vote",
            &foreign,
            &server,
            false,
            StatusCode::PRECONDITION_FAILED,
        ),
        (
            "/raft/custody-v1/vote",
            &caller,
            &server,
            true,
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let mut request = request(path, sender, target, unread(read.clone()));
        if bad_auth {
            request
                .headers_mut()
                .insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
        }
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
    }
    let mut missing = request(
        "/raft/custody-v1/append",
        &caller,
        &server,
        unread(read.clone()),
    );
    missing.headers_mut().remove(SENDER);
    assert_eq!(
        app.oneshot(missing).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(read.load(Ordering::SeqCst), 0);
    assert_eq!(node.raft.metrics().borrow().current_term, before);
    node.raft.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_vote_reaches_real_raft_only_for_matching_sender() {
    let root = tempfile::tempdir().unwrap();
    let (server, caller) = crate::storage::custody::transport_test_actors(root.path()).await;
    let (node, _data) = node().await;
    let (app, _owner) = router_using(&node, Some(Arc::from(AUTH)), Some(server.clone()));
    let body = serde_json::to_vec(&vote(900, 1)).unwrap();
    let refused = app
        .clone()
        .oneshot(request(
            "/raft/custody-v1/vote",
            &caller,
            &server,
            Body::from(body),
        ))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::PRECONDITION_FAILED);
    assert!(node.raft.metrics().borrow().current_term < 900);
    let body = serde_json::to_vec(&vote(901, 2)).unwrap();
    let response = app
        .oneshot(request(
            "/raft/custody-v1/vote",
            &caller,
            &server,
            Body::from(body),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let result: Result<openraft::raft::VoteResponse<NodeId>, openraft::error::RaftError<NodeId>> =
        serde_json::from_slice(&bytes).unwrap();
    assert!(result.unwrap().vote_granted);
    assert_eq!(node.raft.metrics().borrow().current_term, 901);
    node.raft.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_append_persists_real_wal_and_mismatched_snapshot_cannot_mutate() {
    use crate::cluster::network::SnapshotChunk;
    use crate::types::{Entry, LogId, TypeConfig};
    use openraft::RaftLogReader;
    let root = tempfile::tempdir().unwrap();
    let (server, caller) = crate::storage::custody::transport_test_actors(root.path()).await;
    let (node, _data) = node().await;
    let (app, _owner) = router_using(&node, Some(Arc::from(AUTH)), Some(server.clone()));
    let id = LogId::new(openraft::CommittedLeaderId::new(902, 2), 0);
    let rpc = openraft::raft::AppendEntriesRequest::<TypeConfig> {
        vote: Vote::new_committed(902, 2),
        prev_log_id: None,
        entries: vec![Entry {
            log_id: id,
            payload: openraft::EntryPayload::Blank,
        }],
        leader_commit: None,
    };
    let body = serde_json::to_vec(&rpc).unwrap();
    let wrong = app
        .clone()
        .oneshot(request(
            "/raft/custody-v1/append",
            &server,
            &server,
            Body::from(body.clone()),
        ))
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::PRECONDITION_FAILED);
    assert!(
        node.wal
            .clone()
            .try_get_log_entries(..)
            .await
            .unwrap()
            .is_empty()
    );
    let response = app
        .clone()
        .oneshot(request(
            "/raft/custody-v1/append",
            &caller,
            &server,
            Body::from(body),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let result: Result<
        openraft::raft::AppendEntriesResponse<NodeId>,
        openraft::error::RaftError<NodeId>,
    > = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        result.unwrap(),
        openraft::raft::AppendEntriesResponse::Success
    );
    let entries = node.wal.clone().try_get_log_entries(..).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].log_id, id);
    let chunk = SnapshotChunk {
        vote: Vote::new_committed(999, 1),
        meta: openraft::SnapshotMeta {
            last_log_id: None,
            last_membership: Default::default(),
            snapshot_id: "fixture".into(),
        },
        offset: 0,
        done: true,
    };
    let mut snapshot = request(
        "/raft/custody-v1/snapshot",
        &caller,
        &server,
        Body::from("not a snapshot"),
    );
    snapshot.headers_mut().insert(
        crate::cluster::network::SNAPSHOT_HEADER,
        serde_json::to_string(&chunk).unwrap().parse().unwrap(),
    );
    assert_eq!(
        app.oneshot(snapshot).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(node.raft.metrics().borrow().current_term, 902);
    assert_eq!(
        node.wal.clone().try_get_log_entries(..).await.unwrap()[0].log_id,
        id
    );
    node.raft.shutdown().await.unwrap();
}

#[tokio::test]
async fn cached_live_actor_cannot_send_to_replaced_legacy_listener() {
    let root = tempfile::tempdir().unwrap();
    let (server_actor, caller) = crate::storage::custody::transport_test_actors(root.path()).await;
    let (node, _data) = node().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (app, owner) = router_using(&node, Some(Arc::from(AUTH)), Some(server_actor.clone()));
    let task = tokio::spawn(async move {
        let _owner = owner;
        axum::serve(listener, app).await.unwrap()
    });
    let peer = Peer {
        http: crate::api::shard_http::ShardHttp::new(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            Some(Arc::from(AUTH)),
        ),
        target: 1,
        addr: addr.to_string(),
        native: Some(Client::new(caller.clone())),
    };
    let response = peer
        .post_request("vote", Duration::from_secs(2))
        .await
        .unwrap()
        .header(header::CONNECTION, "close")
        .json(&vote(901, 2))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(node.raft.metrics().borrow().current_term, 901);
    task.abort();
    let _ = task.await;
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let (legacy, owner) = router_using(&node, Some(Arc::from(AUTH)), None);
    let task = tokio::spawn(async move {
        let _owner = owner;
        axum::serve(listener, legacy).await.unwrap()
    });
    assert!(
        caller.observe_async(server_actor.token()).await.unwrap(),
        "the old actor intentionally still lives"
    );
    let response = peer
        .post_request("vote", Duration::from_secs(2))
        .await
        .unwrap()
        .json(&vote(999, 2))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "must never fall back to an old mutation route"
    );
    assert_eq!(node.raft.metrics().borrow().current_term, 901);
    // A fresh native client must also refuse an old server, before any RPC.
    let fresh = Client::new(caller);
    assert!(
        fresh
            .headers(&peer.http, &peer.addr, 1, Duration::from_secs(2))
            .await
            .is_err()
    );
    assert_eq!(node.raft.metrics().borrow().current_term, 901);
    task.abort();
    let _ = task.await;
    node.raft.shutdown().await.unwrap();
}
