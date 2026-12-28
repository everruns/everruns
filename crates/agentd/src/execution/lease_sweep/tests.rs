//! Real Raft claim/finish paths retain retry and ownership semantics across hooks.
use super::*;
use crate::host::{Host, LeasedResourceCleanup, StandardHost};
use crate::node::{Node, NodeConfig, now_ms};
use crate::session_records::{RecordOp, apply};
use crate::state::{Response, SessionState};
use crate::store::Store;
use everruns_contracts::runtime::{LeasedResourceStatus, UpsertLeasedResource};
use everruns_contracts::typed_id::{EventId, LeasedResourceId};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn fixture(host: Arc<dyn Host>) -> (tempfile::TempDir, Arc<Node>, SessionId, LeasedResource) {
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
        host,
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
    let mut state = SessionState::default();
    let binding = everruns::hosting::SessionBinding {
        framework: 1,
        behavior: everruns::hosting::AgentBuild::new("fixture", "build-1"),
        harness: None,
        environment: None,
        metadata: json!(null),
    };
    state
        .command(
            session,
            everruns::hosting::spi::session_commands::SessionCommand::Create {
                binding: serde_json::to_value(binding).expect("binding"),
            },
            now_ms() - 120_000,
            EventId::new(),
        )
        .expect("create");
    let response = apply(
        &mut state,
        session,
        RecordOp::UpsertLease {
            input: UpsertLeasedResource {
                session_id: session,
                provider: "fixture".into(),
                resource_type: "sandbox".into(),
                external_id: "original-owned-resource".into(),
                display_name: None,
                owner_user_id: Some(uuid::Uuid::from_u128(11)),
                connection_id: Some(uuid::Uuid::from_u128(12)),
                lease_duration_seconds: 1,
                metadata: json!({}),
            },
            id: LeasedResourceId::new(),
        },
        now_ms() - 120_000,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert!(matches!(response, Response::Value { .. }));
    let lease = state
        .platform
        .records
        .leases
        .values()
        .next()
        .expect("lease")
        .clone();
    node.shared.state.write().sessions.insert(session, state);
    (dir, node, session, lease)
}

/// A host that releases no leases: plain agentd always has a cleaner, so an
/// embedder that opts out is the only way to reach the missing-cleaner path.
struct NoCleanupHost(StandardHost);
impl Host for NoCleanupHost {
    fn lease_cleanup(&self) -> Option<Arc<dyn LeasedResourceCleanup>> {
        None
    }
    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.0.capability_registry()
    }
    fn agent(&self, definition: &serde_json::Value) -> Result<everruns::Agent, String> {
        self.0.agent(definition)
    }
    fn agent_with(
        &self,
        definition: &serde_json::Value,
        orgs: Option<&crate::host::OrgServices>,
    ) -> Result<everruns::Agent, String> {
        self.0.agent_with(definition, orgs)
    }
    fn tools(&self) -> Vec<serde_json::Value> {
        self.0.tools()
    }
    fn register_drivers(&self, drivers: &mut everruns::hosting::services::DriverRegistry) {
        self.0.register_drivers(drivers)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_cleaner_keeps_claimed_resource_retryable_without_duplicate_claim() {
    let (_dir, node, session, lease) = fixture(Arc::new(NoCleanupHost(StandardHost::new()))).await;
    let before = chrono::DateTime::from_timestamp_millis(now_ms()).expect("timestamp");
    assert_eq!(
        sweep(&node.hosting, vec![(session, lease.clone())]).await,
        Pass {
            released: 0,
            failed: 1,
            skipped: 0
        }
    );
    let stored = node.shared.state.read().sessions[&session]
        .platform
        .records
        .leases
        .values()
        .next()
        .expect("stored lease")
        .clone();
    assert_eq!(stored.status, LeasedResourceStatus::CleanupFailed);
    assert_eq!(stored.cleanup_attempts, 1);
    assert_eq!(
        stored.last_cleanup_error.as_deref(),
        Some("leased-resource cleanup is not configured")
    );
    assert!(stored.lease_expires_at >= before + chrono::Duration::seconds(i64::from(RETRY_AFTER)));
    assert_eq!(
        sweep(&node.hosting, vec![(session, lease)]).await,
        Pass {
            released: 0,
            failed: 0,
            skipped: 1
        }
    );
    node.raft.shutdown().await.expect("shutdown");
}

#[derive(Default)]
struct Cleaner(AtomicUsize);
impl LeasedResourceCleanup for Cleaner {
    fn cleanup<'a>(
        &'a self,
        resource: &'a LeasedResource,
        resolver: &'a dyn everruns_core::UserConnectionResolver,
        storage: &'a dyn everruns_core::session_services::SessionStorageStore,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<String>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!(resource.status, LeasedResourceStatus::Cleaning);
            assert_eq!(resource.cleanup_attempts, 1);
            assert!(resource.cleanup_started_at.is_some());
            assert_eq!(resource.owner_user_id, Some(uuid::Uuid::from_u128(11)));
            assert_eq!(resource.connection_id, Some(uuid::Uuid::from_u128(12)));
            let session = resource.session_id.expect("session owner");
            assert!(
                resolver
                    .get_connection_token(session, "fixture")
                    .await?
                    .is_none()
            );
            assert!(
                storage
                    .get_value(session, "fixture-marker")
                    .await?
                    .is_none()
            );
            Ok("fixture provider released original resource".into())
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn selected_cleaner_receives_claim_and_ports_and_finishes_only_once() {
    let cleaner = Arc::new(Cleaner::default());
    let host = StandardHost::new().with_lease_cleanup(cleaner.clone());
    let (_dir, node, session, lease) = fixture(Arc::new(
        crate::capabilities::capability_catalog::CatalogHost {
            inner: Arc::new(host),
            catalog: Arc::new(serde_json::from_value(json!({"version":1})).expect("catalog")),
        },
    ))
    .await;
    assert_eq!(
        sweep(&node.hosting, vec![(session, lease.clone())]).await,
        Pass {
            released: 1,
            failed: 0,
            skipped: 0
        }
    );
    assert_eq!(
        node.shared.state.read().sessions[&session]
            .platform
            .records
            .leases
            .values()
            .next()
            .expect("stored lease")
            .status,
        LeasedResourceStatus::Released
    );
    assert_eq!(
        sweep(&node.hosting, vec![(session, lease)]).await,
        Pass {
            released: 0,
            failed: 0,
            skipped: 1
        }
    );
    assert_eq!(cleaner.0.load(Ordering::SeqCst), 1);
    node.raft.shutdown().await.expect("shutdown");
}
