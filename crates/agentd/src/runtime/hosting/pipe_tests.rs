//! A failed background append must not keep an epoch's lease alive.

use super::*;
use std::collections::BTreeMap;
use std::time::Duration;

use crate::node::{Node, NodeConfig};
use crate::store::Store;

#[tokio::test(flavor = "multi_thread")]
async fn failed_pipe_still_proposes_release_and_forgiveness() {
    let dir = tempfile::tempdir().expect("data directory");
    let node = Node::start(
        NodeConfig {
            shard: 0,
            node_id: 1,
            members: BTreeMap::from([(1, "127.0.0.1:1".to_owned())]),
            data_dir: dir.path().to_path_buf(),
            store: Store::open("memory://").expect("store"),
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
    .expect("node");
    node.bootstrap().await.expect("bootstrap");
    tokio::time::timeout(Duration::from_secs(10), async {
        while !node.is_leader() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("leader");

    let session = SessionId::new();
    let inner = node.hosting.inner.clone();
    let epoch = Epoch {
        poke: Arc::new(actors::Poke::new(
            actors::Seen::of(&SessionState::default()),
        )),
        claimed_wake_at: None,
        riding: parking_lot::Mutex::new(Vec::new()),
        deltas: deltas::sink(inner.clone(), session, 1),
        fence: 1,
        actor_fence: RwLock::new(ActorFence::new(session, "exec", 1)),
        hand_off: Arc::new(AtomicBool::new(false)),
        stored: parking_lot::Mutex::new(None),
        pipe: Pipe::start(inner.clone(), session),
    };
    epoch.pipe.state.lock().failed = Some("background append failed".into());
    let ports = Ports {
        inner,
        session,
        epoch: Some(Arc::new(epoch)),
    };

    let normal = ports
        .order(Command::Progress {
            session,
            holder: "exec".into(),
            fence: 1,
            now_ms: now_ms(),
            forgive: false,
        })
        .await;
    assert!(
        normal
            .unwrap_err()
            .to_string()
            .contains("background append failed"),
        "ordinary writes stay fenced"
    );
    let forgiven = ports
        .order(Command::Progress {
            session,
            holder: "exec".into(),
            fence: 1,
            now_ms: now_ms(),
            forgive: true,
        })
        .await
        .expect("forgiveness reaches Raft");
    assert!(matches!(forgiven, Response::NotFound));
    let released = ports
        .order(Command::Release {
            session,
            holder: "exec".into(),
            fence: 1,
            consumed: 0,
            hand_off: false,
            receipts: Vec::new(),
            now_ms: now_ms(),
            release_id: None,
        })
        .await
        .expect("release reaches Raft");
    assert!(matches!(released, Response::NotFound));
}
