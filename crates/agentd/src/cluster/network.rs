//! Raft RPC between the nodes of a shard, over HTTP: JSON bodies, except a
//! snapshot chunk's bytes, which travel raw (see [`SnapshotChunk`]).

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;
use std::time::Duration;

use openraft::BasicNode;
use openraft::error::{
    InstallSnapshotError, NetworkError, RPCError, RaftError, RemoteError, Unreachable,
};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::task::AbortOnDropHandle;

use crate::catchup::CatchUp;
use crate::types::{LogId, NodeId, Raft, TypeConfig, Vote};

#[cfg(unix)]
mod native;
mod payload;
pub use payload::AdmissionOwner;

/// Most bytes of log entries one append carries.
pub(crate) const APPEND_BUDGET_BYTES: usize = 256 * 1024;

/// Header carrying a snapshot chunk's metadata; the body is its raw bytes.
pub const SNAPSHOT_HEADER: &str = "x-raft-snapshot";

/// A snapshot chunk without its bytes (`InstallSnapshotRequest` minus
/// `data`), sent as JSON in [`SNAPSHOT_HEADER`].
///
/// Decision: snapshot bytes travel raw, not inside JSON, where a byte array
/// is a list of numbers about four times its size to write and parse. A
/// follower that fell behind the leader's purged log can only catch up by
/// snapshot, and while one chunk is slower than the election timeout it
/// calls an election, cancels the transfer and starts over: a 75 000
/// session shard (a 150 MB snapshot) never recovered from losing a node.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SnapshotChunk {
    pub vote: openraft::Vote<NodeId>,
    pub meta: openraft::SnapshotMeta<NodeId, BasicNode>,
    pub offset: u64,
    pub done: bool,
}

/// Creates one HTTP client per peer.
#[derive(Clone)]
pub struct Network {
    http: crate::api::shard_http::ShardHttp,
    /// Peers serve Raft on their address's port plus this (0: the same
    /// listener as everything else). See [`Isolation`].
    port_offset: u16,
    #[cfg(unix)]
    actor: Option<crate::storage::custody::CustodyOwner>,
}

impl Network {
    #[expect(
        clippy::expect_used,
        reason = "a client with no TLS config only fails to build when the TLS backend cannot start, and a node is useless without one"
    )]
    pub fn new(port_offset: u16, token: crate::node_control::LinkToken) -> Self {
        Self {
            http: crate::api::shard_http::ShardHttp::new(
                reqwest::Client::builder()
                    .no_proxy() // fleet traffic is direct, whatever the system proxy says
                    .pool_max_idle_per_host(64)
                    .tcp_nodelay(true)
                    .build()
                    .expect("http client"),
                token,
            ),
            port_offset,
            #[cfg(unix)]
            actor: None,
        }
    }
    #[cfg(unix)]
    pub(crate) fn with_actor(mut self, actor: crate::storage::custody::CustodyOwner) -> Self {
        self.actor = Some(actor);
        self
    }
}

/// Where a member serves Raft: its address, with `offset` added to the port.
pub fn raft_addr(addr: &str, offset: u16) -> String {
    if offset == 0 {
        return addr.to_string();
    }
    match addr.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => format!("{host}:{}", port.saturating_add(offset)),
            Err(_) => addr.to_string(),
        },
        None => addr.to_string(),
    }
}

pub struct Peer {
    http: crate::api::shard_http::ShardHttp,
    target: NodeId,
    addr: String,
    #[cfg(unix)]
    native: Option<native::Client>,
}

impl RaftNetworkFactory<TypeConfig> for Network {
    type Network = Peer;

    async fn new_client(&mut self, target: NodeId, node: &BasicNode) -> Self::Network {
        Peer {
            http: self.http.clone(),
            target,
            addr: raft_addr(&node.addr, self.port_offset),
            #[cfg(unix)]
            native: self.actor.clone().map(native::Client::new),
        }
    }
}

/// Serialize the admitted prefix directly into its final HTTP body. Sizing a
/// second JSON copy used to walk every payload again before reqwest encoded it.
/// The budget excludes envelope bytes, as before; a single oversized first
/// entry must still make progress when replaying an older log.
fn append_body<E: Serialize>(
    vote: &Vote,
    prev_log_id: &Option<LogId>,
    entries: &[E],
    leader_commit: &Option<LogId>,
    budget: usize,
) -> serde_json::Result<(Vec<u8>, usize)> {
    let mut body = Vec::new();
    body.extend_from_slice(b"{\"vote\":");
    serde_json::to_writer(&mut body, vote)?;
    body.extend_from_slice(b",\"prev_log_id\":");
    serde_json::to_writer(&mut body, prev_log_id)?;
    body.extend_from_slice(b",\"leader_commit\":");
    serde_json::to_writer(&mut body, leader_commit)?;
    body.extend_from_slice(b",\"entries\":[");
    let mut payload_bytes = 0;
    let mut sent = 0;
    for (index, entry) in entries.iter().enumerate() {
        let start = body.len();
        if index > 0 {
            body.push(b',');
        }
        serde_json::to_writer(&mut body, entry)?;
        let size = body.len() - start - usize::from(index > 0);
        if index > 0 && payload_bytes + size > budget {
            body.truncate(start);
            break;
        }
        payload_bytes += size;
        sent += 1;
    }
    body.extend_from_slice(b"]}");
    Ok((body, sent))
}

impl Peer {
    async fn post_request(
        &self,
        path: &str,
        ttl: Duration,
    ) -> std::io::Result<reqwest::RequestBuilder> {
        let started = tokio::time::Instant::now();
        #[cfg(unix)]
        let native = if let Some(client) = &self.native {
            Some(
                tokio::time::timeout(
                    ttl,
                    client.headers(&self.http, &self.addr, self.target, ttl),
                )
                .await
                .map_err(|_| std::io::Error::other("native peer proof timed out"))??,
            )
        } else {
            None
        };
        #[cfg(unix)]
        let prefix = if native.is_some() {
            native::PREFIX
        } else {
            "/raft"
        };
        #[cfg(not(unix))]
        let prefix = "/raft";
        let remaining = ttl
            .checked_sub(started.elapsed())
            .filter(|duration| !duration.is_zero())
            .ok_or_else(|| std::io::Error::other("Raft RPC deadline elapsed before send"))?;
        let request = self
            .http
            .post(format!("http://{}{prefix}/{path}", self.addr))
            .header(crate::protocol::HEADER, crate::protocol::supported_range())
            .timeout(remaining);
        #[cfg(unix)]
        let request = if let Some((sender, target)) = native {
            request
                .header(native::SENDER, sender)
                .header(native::TARGET, target)
        } else {
            request
        };
        Ok(request)
    }
    // openraft's RPCError is the transport's error type, not ours to shrink.
    #[allow(clippy::result_large_err)]
    async fn call<Req, Resp, E>(
        &self,
        path: &str,
        body: &Req,
        ttl: Duration,
    ) -> Result<Resp, RPCError<NodeId, BasicNode, RaftError<NodeId, E>>>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
        E: std::error::Error + DeserializeOwned,
    {
        let body = serde_json::to_vec(body)
            .map_err(|error| RPCError::Network(NetworkError::new(&error)))?;
        self.call_encoded(path, body, ttl).await
    }

    #[allow(clippy::result_large_err)]
    async fn call_encoded<Resp, E>(
        &self,
        path: &str,
        body: Vec<u8>,
        ttl: Duration,
    ) -> Result<Resp, RPCError<NodeId, BasicNode, RaftError<NodeId, E>>>
    where
        Resp: DeserializeOwned,
        E: std::error::Error + DeserializeOwned,
    {
        let started = tokio::time::Instant::now();
        let response = self
            .post_request(path, ttl)
            .await
            .map_err(|error| RPCError::Unreachable(Unreachable::new(&error)))?
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| {
                if error.is_connect() {
                    RPCError::Unreachable(Unreachable::new(&error))
                } else {
                    RPCError::Network(NetworkError::new(&error))
                }
            })?;
        if let Err(error) = response.error_for_status_ref() {
            drop(response);
            // OpenRaft retries Network errors immediately. A follower out of
            // bulk slots can refuse thousands of appends per second. Pace
            // fast refusals within this RPC's budget, leaving votes alone.
            if path == "append" && error.status() == Some(reqwest::StatusCode::SERVICE_UNAVAILABLE)
            {
                let retry_at = started + Duration::from_millis(20).min(ttl / 4);
                if retry_at > tokio::time::Instant::now() {
                    tokio::time::sleep_until(retry_at).await;
                }
            }
            return Err(RPCError::Network(NetworkError::new(&error)));
        }
        let result: Result<Resp, RaftError<NodeId, E>> = response
            .json()
            .await
            .map_err(|error| RPCError::Network(NetworkError::new(&error)))?;
        result.map_err(|error| RPCError::RemoteError(RemoteError::new(self.target, error)))
    }
}

impl RaftNetwork<TypeConfig> for Peer {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        option: RPCOption,
    ) -> Result<AppendEntriesResponse<NodeId>, RPCError<NodeId, BasicNode, RaftError<NodeId>>> {
        // Decision: openraft bounds every append by the heartbeat interval and
        // retries the same range after a timeout, so a range too big to ship
        // and fsync in one interval (a follower catching up, a loaded host)
        // would never land. Send a prefix that fits a byte budget and report
        // it as a partial success; the next append carries on from there.
        // Destructure exhaustively: a future OpenRaft request field must be
        // represented in the wire encoder rather than silently omitted.
        let AppendEntriesRequest {
            vote,
            prev_log_id,
            entries,
            leader_commit,
        } = rpc;
        let (body, sent) = append_body(
            &vote,
            &prev_log_id,
            &entries,
            &leader_commit,
            APPEND_BUDGET_BYTES,
        )
        .map_err(|error| RPCError::Network(NetworkError::new(&error)))?;
        let partial = sent < entries.len();
        let last = sent.checked_sub(1).map(|index| entries[index].log_id);
        let response: AppendEntriesResponse<NodeId> =
            self.call_encoded("append", body, option.hard_ttl()).await?;
        Ok(match response {
            AppendEntriesResponse::Success if partial => {
                AppendEntriesResponse::PartialSuccess(last)
            }
            other => other,
        })
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        option: RPCOption,
    ) -> Result<
        InstallSnapshotResponse<NodeId>,
        RPCError<NodeId, BasicNode, RaftError<NodeId, InstallSnapshotError>>,
    > {
        let chunk = SnapshotChunk {
            vote: rpc.vote,
            meta: rpc.meta,
            offset: rpc.offset,
            done: rpc.done,
        };
        let header = serde_json::to_string(&chunk)
            .map_err(|error| RPCError::Network(NetworkError::new(&error)))?;
        let response = self
            .post_request("snapshot", option.hard_ttl().max(Duration::from_secs(30)))
            .await
            .map_err(|error| RPCError::Unreachable(Unreachable::new(&error)))?
            .header(SNAPSHOT_HEADER, header)
            .body(rpc.data)
            .send()
            .await
            .map_err(|error| {
                if error.is_connect() {
                    RPCError::Unreachable(Unreachable::new(&error))
                } else {
                    RPCError::Network(NetworkError::new(&error))
                }
            })?;
        let result: Result<
            InstallSnapshotResponse<NodeId>,
            RaftError<NodeId, InstallSnapshotError>,
        > = response
            .error_for_status()
            .map_err(|error| RPCError::Network(NetworkError::new(&error)))?
            .json()
            .await
            .map_err(|error| RPCError::Network(NetworkError::new(&error)))?;
        result.map_err(|error| RPCError::RemoteError(RemoteError::new(self.target, error)))
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<NodeId>,
        option: RPCOption,
    ) -> Result<VoteResponse<NodeId>, RPCError<NodeId, BasicNode, RaftError<NodeId>>> {
        self.call("vote", &rpc, option.hard_ttl()).await
    }
}

/// How many threads a node with its own Raft listener gives Raft.
const RAFT_THREADS: usize = 2;

/// Raft on its own listener and threads.
///
/// Decision: Raft traffic does not share a node's HTTP listener and Tokio
/// threads with client traffic. openraft gives a follower one heartbeat
/// interval to take an append, and two seconds at most to answer a vote.
/// In EKS run 43774871232, on a 48-vCPU host running flat out, those
/// requests waited in the same queues as tens of thousands of client
/// requests and missed their deadlines: three shards stopped committing for
/// about 20 minutes each, with elections every few seconds, while client
/// requests piled up until nodes ran out of memory. Raft's own threads and
/// listener answer in milliseconds whatever the client load, and the
/// operating system schedules them like any other thread.
///
/// The threads belong to the node: dropping it stops them, as a lost node
/// would.
pub struct Isolation {
    runtime: Option<tokio::runtime::Runtime>,
}

impl Isolation {
    /// Threads for a node whose Raft listens at `offset` above its port;
    /// none when `offset` is 0 (Raft shares the caller's).
    pub fn new(offset: u16) -> anyhow::Result<Self> {
        let runtime = (offset > 0)
            .then(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(RAFT_THREADS)
                    .thread_name("shard-raft")
                    .enable_all()
                    .build()
            })
            .transpose()?;
        Ok(Self { runtime })
    }

    #[cfg(unix)]
    pub(crate) fn handle(&self) -> tokio::runtime::Handle {
        self.runtime
            .as_ref()
            .map_or_else(tokio::runtime::Handle::current, |runtime| {
                runtime.handle().clone()
            })
    }

    /// Run `future` on Raft's threads (the caller's when shared). Raft's
    /// tasks run where it is created.
    pub async fn run<F>(&self, future: F) -> anyhow::Result<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match &self.runtime {
            Some(runtime) => Ok(runtime.spawn(future).await?),
            None => Ok(future.await),
        }
    }

    /// Serve Raft on its own threads until the node's serving task drops the
    /// returned handle. In-flight RPCs may keep the runtime alive past shutdown.
    #[must_use = "dropping the handle stops the Raft listener"]
    pub fn serve(
        &self,
        listener: std::net::TcpListener,
        router: axum::Router,
    ) -> anyhow::Result<AbortOnDropHandle<()>> {
        let Some(runtime) = &self.runtime else {
            anyhow::bail!("raft shares the node's listener");
        };
        let _entered = runtime.enter();
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let server = runtime.spawn(async move {
            if let Err(error) = axum::serve(listener, router.into_make_service()).await {
                tracing::error!(error = %error.with_causes(), "raft listener stopped");
            }
        });
        Ok(AbortOnDropHandle::new(server))
    }
}

impl Drop for Isolation {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Raft's routes and their admission lifetime. The listener keeps a weak
/// Node reference; only dispatched RPCs retain the Node and its WAL/runtime.
/// The caller must keep the owner until it stops serving this node.
pub fn router(
    node: &Arc<crate::node::Node>,
    token: crate::node_control::LinkToken,
) -> (axum::Router, AdmissionOwner) {
    #[cfg(unix)]
    let actor = node
        .wal
        .custody()
        .and_then(|custody| custody.actor())
        .cloned();
    router_using(
        node,
        token,
        #[cfg(unix)]
        actor,
    )
}

fn router_using(
    node: &Arc<crate::node::Node>,
    token: crate::node_control::LinkToken,
    #[cfg(unix)] actor: Option<crate::storage::custody::CustodyOwner>,
) -> (axum::Router, AdmissionOwner) {
    use axum::routing::{get, post};
    #[cfg(unix)]
    let prefix = if actor.is_some() {
        native::PREFIX
    } else {
        "/raft"
    };
    #[cfg(not(unix))]
    let prefix = "/raft";
    let (admission, owner) = payload::new(node);
    let slots = admission.slots.clone();
    let bulk = axum::Router::new()
        .route(&format!("{prefix}/append"), post(append))
        .route(&format!("{prefix}/snapshot"), post(snapshot))
        .layer(axum::middleware::from_fn_with_state(
            admission,
            payload::admit,
        ));
    let router = axum::Router::new()
        .merge(bulk)
        .route("/raft/protocol", get(|| async { "ok" }))
        .route(&format!("{prefix}/vote"), post(vote))
        // Individual valid snapshots and first oversized log entries must
        // still make progress. Aggregate decoded bulk work is bounded by
        // admission before either body extractor runs; votes stay ungated.
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state((node.raft.clone(), node.catchup.clone()))
        .layer(axum::middleware::from_fn_with_state(
            slots,
            payload::running,
        ));
    #[cfg(unix)]
    let router = native::layer(router, actor);
    let router = router
        .layer(axum::middleware::from_fn(protocol_header))
        // THREAT[TM-AUTH-043]: authenticate before consuming admission.
        .layer(axum::middleware::from_fn_with_state(
            token,
            crate::node_control::require_peer_token,
        ));
    (router, owner)
}

async fn protocol_header(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    if let Ok(value) = crate::protocol::supported_range().parse() {
        response
            .headers_mut()
            .insert(crate::protocol::HEADER, value);
    }
    response
}

type RaftState = axum::extract::State<(Raft, Arc<CatchUp>)>;

async fn append(
    axum::extract::State((raft, catchup)): RaftState,
    axum::Extension(ticket): axum::Extension<payload::Ticket>,
    #[cfg(unix)] sender: Option<axum::Extension<crate::storage::custody::CustodyToken>>,
    axum::Json(rpc): axum::Json<AppendEntriesRequest<TypeConfig>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    #[cfg(unix)]
    if !native::valid_sender(sender, &rpc.vote) {
        return axum::http::StatusCode::PRECONDITION_FAILED.into_response();
    }
    payload::dispatch(ticket, async move {
        if let Some(commit) = rpc.leader_commit {
            catchup.heard(commit.index);
        }
        let started = std::time::Instant::now();
        let response = raft.append_entries(rpc).await;
        crate::prof::add("append_entries", started, 1);
        axum::Json(response).into_response()
    })
    .await
}

async fn vote(
    axum::extract::State((raft, _)): RaftState,
    #[cfg(unix)] sender: Option<axum::Extension<crate::storage::custody::CustodyToken>>,
    axum::Json(rpc): axum::Json<VoteRequest<NodeId>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    #[cfg(unix)]
    if !native::valid_sender(sender, &rpc.vote) {
        return axum::http::StatusCode::PRECONDITION_FAILED.into_response();
    }
    axum::Json(raft.vote(rpc).await).into_response()
}

async fn snapshot(
    axum::extract::State((raft, catchup)): RaftState,
    headers: axum::http::HeaderMap,
    axum::Extension(ticket): axum::Extension<payload::Ticket>,
    #[cfg(unix)] sender: Option<axum::Extension<crate::storage::custody::CustodyToken>>,
    data: axum::body::Bytes,
) -> Result<axum::response::Response, (axum::http::StatusCode, String)> {
    use axum::response::IntoResponse;
    let chunk: SnapshotChunk = headers
        .get(SNAPSHOT_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| serde_json::from_str(value).ok())
        .ok_or_else(|| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                "missing snapshot chunk header".into(),
            )
        })?;
    #[cfg(unix)]
    if !native::valid_sender(sender, &chunk.vote) {
        return Err((
            axum::http::StatusCode::PRECONDITION_FAILED,
            "native sender differs from Raft vote".into(),
        ));
    }
    let last = chunk.meta.last_log_id;
    let rpc = InstallSnapshotRequest::<TypeConfig> {
        vote: chunk.vote,
        meta: chunk.meta,
        offset: chunk.offset,
        data: Vec::from(data),
        done: chunk.done,
    };
    Ok(payload::dispatch(ticket, async move {
        if let Some(last) = last {
            catchup.heard(last.index);
        }
        axum::Json(raft.install_snapshot(rpc).await).into_response()
    })
    .await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_listener_stops_before_raft_runtime_drops() {
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let isolation = Isolation::new(1).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = isolation.serve(listener, axum::Router::new()).unwrap();
        assert!(TcpListener::bind(addr).is_err());
        // An in-flight RPC can still own the node (and its Raft runtime).
        drop(server);
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Err(error) = TcpListener::bind(addr) {
            assert!(Instant::now() < deadline, "rebind {addr}: {error}");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(isolation);
    }

    #[derive(Debug, serde::Deserialize)]
    struct TestError;

    impl std::fmt::Display for TestError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("remote error")
        }
    }

    impl std::error::Error for TestError {}

    fn entry(index: u64, data: String) -> crate::types::Entry {
        crate::types::Entry {
            log_id: LogId::new(openraft::CommittedLeaderId::new(7, 2), index),
            payload: openraft::EntryPayload::Normal(crate::state::Command::Part {
                id: uuid::Uuid::nil(),
                seq: 0,
                total: 1,
                at_ms: 1,
                data,
            }),
        }
    }

    #[test]
    fn prepared_append_matches_the_existing_json_wire_format() {
        let previous = Some(LogId::new(openraft::CommittedLeaderId::new(7, 2), 10));
        for entries in [Vec::new(), vec![entry(11, "\"\\\n\t你好".repeat(8))]] {
            let request = AppendEntriesRequest::<TypeConfig> {
                vote: Vote::new(7, 2),
                prev_log_id: previous,
                entries,
                leader_commit: previous,
            };
            let (body, sent) = append_body(
                &request.vote,
                &request.prev_log_id,
                &request.entries,
                &request.leader_commit,
                APPEND_BUDGET_BYTES,
            )
            .unwrap();
            assert_eq!(sent, request.entries.len());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::to_value(&request).unwrap()
            );
            let decoded: AppendEntriesRequest<TypeConfig> = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                serde_json::to_value(decoded).unwrap(),
                serde_json::to_value(request).unwrap()
            );
        }
    }

    #[test]
    fn append_encoding_traverses_payloads_once_instead_of_twice() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counted<'a>(&'a AtomicUsize);
        impl Serialize for Counted<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.fetch_add(1, Ordering::SeqCst);
                serializer.serialize_str("large payload \"é\"\n")
            }
        }
        let count = AtomicUsize::new(0);
        let entries = [Counted(&count)];
        // Previous network path: a sizing copy, then reqwest's HTTP body.
        let _ = serde_json::to_vec(&entries[0]).unwrap();
        let _ = reqwest::Client::new()
            .post("http://127.0.0.1/raft/append")
            .json(&entries)
            .build()
            .unwrap();
        assert_eq!(count.swap(0, Ordering::SeqCst), 2);
        let (_, sent) = append_body(&Vote::new(7, 2), &None, &entries, &None, 1024).unwrap();
        assert_eq!(sent, 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn append_budget_uses_encoded_bytes_and_preserves_oversized_progress() {
        let entries = ["\"\\é".repeat(10), "second".into(), "third".into()];
        let first_size = serde_json::to_vec(&entries[0]).unwrap().len();
        let second_size = serde_json::to_vec(&entries[1]).unwrap().len();
        for (budget, expected) in [
            (0, 1),
            (first_size + second_size - 1, 1),
            (first_size + second_size, 2),
        ] {
            let (body, sent) =
                append_body(&Vote::new(7, 2), &None, &entries, &None, budget).unwrap();
            assert_eq!(sent, expected);
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                json["entries"],
                serde_json::to_value(&entries[..expected]).unwrap()
            );
        }
    }

    #[test]
    fn append_serialization_errors_are_not_treated_as_zero_bytes() {
        struct Invalid;
        impl Serialize for Invalid {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("injected serialization failure"))
            }
        }
        let error = append_body(&Vote::new(7, 2), &None, &[Invalid], &None, 1024).unwrap_err();
        assert!(error.to_string().contains("injected serialization failure"));
    }

    #[tokio::test]
    async fn prepared_append_preserves_partial_success_and_authentication() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/raft/append",
            axum::routing::post(|headers: axum::http::HeaderMap, axum::Json(request): axum::Json<AppendEntriesRequest<TypeConfig>>| async move {
                assert_eq!(headers[reqwest::header::CONTENT_TYPE], "application/json");
                assert_eq!(headers[reqwest::header::AUTHORIZATION], "Bearer fleet-secret");
                assert_eq!(headers[crate::protocol::HEADER], crate::protocol::supported_range());
                assert_eq!(request.entries.len(), 1);
                assert_eq!(request.entries[0].log_id.index, 11);
                assert_eq!(request.prev_log_id.unwrap().index, 10);
                assert_eq!(request.leader_commit.unwrap().index, 10);
                axum::Json(Ok::<_, RaftError<NodeId>>(AppendEntriesResponse::<NodeId>::Success))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut peer = Peer {
            http: crate::api::shard_http::ShardHttp::new(
                reqwest::Client::new(),
                Some(Arc::from("fleet-secret")),
            ),
            target: 1,
            addr: addr.to_string(),
            #[cfg(unix)]
            native: None,
        };
        let previous = Some(LogId::new(openraft::CommittedLeaderId::new(7, 2), 10));
        let first = entry(11, "a".repeat(APPEND_BUDGET_BYTES / 2 + 1024));
        let last = first.log_id;
        let response = peer
            .append_entries(
                AppendEntriesRequest {
                    vote: Vote::new(7, 2),
                    prev_log_id: previous,
                    entries: vec![first, entry(12, "b".repeat(APPEND_BUDGET_BYTES / 2 + 1024))],
                    leader_commit: previous,
                },
                RPCOption::new(Duration::from_secs(5)),
            )
            .await
            .unwrap();
        assert_eq!(response, AppendEntriesResponse::PartialSuccess(Some(last)));
        server.abort();
    }

    #[tokio::test]
    async fn append_overload_preserves_status_and_paces_immediate_retries() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/raft/append",
            axum::routing::post(|headers: axum::http::HeaderMap| async move {
                let supported = crate::protocol::supported_range();
                assert_eq!(
                    headers
                        .get(crate::protocol::HEADER)
                        .and_then(|value| value.to_str().ok()),
                    Some(supported.as_str())
                );
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let peer = Peer {
            http: crate::api::shard_http::ShardHttp::new(reqwest::Client::new(), None),
            target: 1,
            addr: addr.to_string(),
            #[cfg(unix)]
            native: None,
        };
        let started = tokio::time::Instant::now();
        for _ in 0..4 {
            let error = peer
                .call::<_, serde_json::Value, TestError>(
                    "append",
                    &serde_json::json!({}),
                    Duration::from_millis(300),
                )
                .await
                .unwrap_err();
            assert!(matches!(error, RPCError::Network(_)), "{error}");
            assert!(error.to_string().contains("503"), "{error}");
        }
        assert!(started.elapsed() >= Duration::from_millis(80));
        server.abort();
    }

    #[tokio::test]
    async fn raft_responses_advertise_the_readable_protocol_range() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .route("/raft/test", axum::routing::get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(protocol_header));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let response = reqwest::Client::new()
            .get(format!("http://{addr}/raft/test"))
            .send()
            .await
            .unwrap();
        let supported = crate::protocol::supported_range();
        assert_eq!(
            response
                .headers()
                .get(crate::protocol::HEADER)
                .and_then(|value| value.to_str().ok()),
            Some(supported.as_str())
        );
        server.abort();
    }

    #[test]
    fn raft_listens_at_an_offset_from_the_node_port() {
        assert_eq!(raft_addr("shard0-1.shard0:7000", 1), "shard0-1.shard0:7001");
        assert_eq!(raft_addr("127.0.0.1:7101", 1000), "127.0.0.1:8101");
        assert_eq!(raft_addr("127.0.0.1:7101", 0), "127.0.0.1:7101");
        assert_eq!(raft_addr("no-port", 5), "no-port");
    }
}
