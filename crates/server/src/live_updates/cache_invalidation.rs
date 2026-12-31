// Keeps the in-memory feature flag overrides, agent/harness configuration
// rows and the worker ingress floor exact: LISTEN for their triggers and drop what changed.
//
// Decision: the caches are live only while this loop is listening. Connecting
// (or losing the connection) clears them, so a notification missed during a
// reconnect cannot leave an old value behind; see
// `storage/backend/org_feature_flag_cache.rs` and `config_row_cache.rs`.

use everruns_contracts::error_causes::WithCauses as _;
use std::time::Duration;

use tracing::{info, warn};

use crate::storage::{
    CONFIG_ROWS_CHANNEL, ConfigRowCache, ConfigRowChange, ORG_FEATURE_FLAGS_CHANNEL,
    OrgFeatureFlagCache,
};

const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The caches one listener keeps exact.
#[derive(Clone)]
pub struct Caches {
    pub flags: OrgFeatureFlagCache,
    pub config_rows: ConfigRowCache,
}

impl Caches {
    fn set_live(&self, live: bool) {
        self.flags.set_live(live);
        self.config_rows.set_live(live);
    }
}

/// Start the listener for the life of the process.
pub fn spawn(database_url: String, caches: Caches) {
    tokio::spawn(async move {
        loop {
            listen(&database_url, &caches).await;
            caches.set_live(false);
            tokio::time::sleep(RETRY_AFTER).await;
        }
    });
}

async fn listen(database_url: &str, caches: &Caches) {
    let mut listener = match sqlx::postgres::PgListener::connect(database_url).await {
        Ok(listener) => listener,
        Err(error) => {
            warn!(error = %error.with_causes(), "Cache listener could not connect; reads go to the tables");
            return;
        }
    };
    if let Err(error) = listener
        .listen_all([ORG_FEATURE_FLAGS_CHANNEL, CONFIG_ROWS_CHANNEL])
        .await
    {
        warn!(error = %error.with_causes(), "Cache listener could not LISTEN; reads go to the tables");
        return;
    }
    caches.set_live(true);
    info!("Feature flags and agent/harness rows cached; cleared on change");
    loop {
        // `try_recv` reports a lost connection as `None`. Whatever was sent
        // while it was down is gone, so the run ends and the caches with it.
        match listener.try_recv().await {
            Ok(Some(notification)) => apply(caches, notification.channel(), notification.payload()),
            Ok(None) => {
                warn!("Cache listener lost its connection; reads go to the tables");
                return;
            }
            Err(error) => {
                warn!(error = %error.with_causes(), "Cache listener failed; reads go to the tables");
                return;
            }
        }
    }
}

fn apply(caches: &Caches, channel: &str, payload: &str) {
    if channel == ORG_FEATURE_FLAGS_CHANNEL {
        match payload.parse::<i64>() {
            Ok(org_id) => caches.flags.invalidate(org_id),
            Err(_) => {
                warn!(payload, "Bad feature flag notification");
                // Unknown org: clear them all.
                caches.flags.set_live(true);
            }
        }
    } else if channel == CONFIG_ROWS_CHANNEL {
        match ConfigRowChange::parse(payload) {
            Some(change) => caches.config_rows.invalidate(change),
            None => {
                warn!(payload, "Bad configuration row notification");
                caches.config_rows.set_live(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::Caches;
    use crate::storage::{CreateHarnessRow, StorageBackend};

    async fn listening(db: &StorageBackend) {
        let url = db.database().test_database().unwrap().url().to_string();
        let caches = Caches {
            flags: db.org_feature_flag_cache().clone(),
            config_rows: db.config_row_cache().clone(),
        };
        super::spawn(url, caches.clone());
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !caches.flags.is_live() || !caches.config_rows.is_live() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("listener connects");
    }

    async fn eventually<F, Fut>(mut check: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !check().await {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok()
    }

    // A write that bypasses this backend (another replica, a migration, psql)
    // reaches the cache through the trigger.
    #[tokio::test]
    async fn a_write_elsewhere_clears_the_cache_through_the_trigger() {
        let db = StorageBackend::test_database();
        listening(&db).await;

        db.replace_org_feature_flags(1, &HashMap::from([("skills".into(), true)]))
            .await
            .unwrap();
        assert!(db.list_org_feature_flags(1).await.unwrap()["skills"]);

        db.database()
            .replace_org_feature_flags(1, &HashMap::from([("skills".into(), false)]))
            .await
            .unwrap();
        let seen =
            eventually(|| async { !db.list_org_feature_flags(1).await.unwrap()["skills"] }).await;
        assert!(seen, "the other writer's revocation is read back");
    }

    #[tokio::test]
    async fn a_harness_or_capability_change_is_read_back() {
        let db = StorageBackend::test_database();
        listening(&db).await;
        let org_id = everruns_core::DEFAULT_ORG_ID;
        let harness = db
            .create_harness(org_id, harness_row("cached"))
            .await
            .unwrap();
        let read = db.get_harness(org_id, harness.id).await.unwrap().unwrap();
        assert_eq!(read.system_prompt.as_deref(), Some("before"));
        assert!(
            db.get_harness_capabilities(harness.id.uuid())
                .await
                .unwrap()
                .is_empty()
        );

        // Another org never sees the row, cached or not.
        assert!(
            db.get_harness(org_id + 1, harness.id)
                .await
                .unwrap()
                .is_none()
        );

        sqlx::query("UPDATE harnesses SET system_prompt = 'after' WHERE id = $1")
            .bind(harness.id.uuid())
            .execute(db.pool())
            .await
            .unwrap();
        db.set_harness_capabilities(
            harness.id.uuid(),
            vec![("guardrails".to_string(), 0, serde_json::json!({}))],
        )
        .await
        .unwrap();

        let seen = eventually(|| async {
            let row = db.get_harness(org_id, harness.id).await.unwrap().unwrap();
            let caps = db
                .get_harness_capabilities(harness.id.uuid())
                .await
                .unwrap();
            row.system_prompt.as_deref() == Some("after") && caps.len() == 1
        })
        .await;
        assert!(
            seen,
            "the edited harness and its capabilities are read back"
        );
    }

    #[tokio::test]
    async fn a_provider_edit_is_read_back() {
        let db = StorageBackend::test_database();
        listening(&db).await;
        let org_id = everruns_core::DEFAULT_ORG_ID;
        let provider = db
            .create_provider(
                org_id,
                crate::storage::CreateProviderRow {
                    name: format!("cached-{}", uuid::Uuid::now_v7()),
                    provider_type: "llmsim".into(),
                    base_url: Some("http://before".into()),
                    api_key_encrypted: None,
                    settings: None,
                },
            )
            .await
            .unwrap();
        let id = provider.id.uuid();
        let read = db.get_provider_config(org_id, id).await.unwrap().unwrap();
        assert_eq!(read.base_url.as_deref(), Some("http://before"));
        assert!(
            db.get_provider_config(org_id + 1, id)
                .await
                .unwrap()
                .is_none()
        );

        sqlx::query("UPDATE providers SET base_url = 'http://after' WHERE id = $1")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let seen = eventually(|| async {
            let row = db.get_provider_config(org_id, id).await.unwrap().unwrap();
            row.base_url.as_deref() == Some("http://after")
        })
        .await;
        assert!(seen, "the edited provider is read back");
    }

    // The observer listener reads an org's active observers from memory on
    // every event; adding or pausing one must reach it.
    #[tokio::test]
    async fn an_observer_added_or_paused_is_read_back() {
        let db = StorageBackend::test_database();
        listening(&db).await;
        let org_id = everruns_core::DEFAULT_ORG_ID;
        let ours = |rows: &[crate::storage::ObserverRow], id| rows.iter().any(|o| o.id == id);
        // Warm the cache before the observer exists.
        let before = db.cached_active_observers(org_id).await.unwrap();

        let observer = db
            .database()
            .create_observer(
                org_id,
                crate::storage::CreateObserverRow {
                    system_kind: None,
                    public_id: format!("observer_{}", uuid::Uuid::now_v7().simple()),
                    name: "cached".into(),
                    description: None,
                    match_config: serde_json::json!({}),
                    sampling_rate: 1.0,
                    scorers: serde_json::json!([]),
                    alert: None,
                },
            )
            .await
            .unwrap();
        assert!(!ours(&before, observer.id));
        let seen = eventually(|| async {
            ours(
                &db.cached_active_observers(org_id).await.unwrap(),
                observer.id,
            )
        })
        .await;
        assert!(seen, "the new observer is read back");

        sqlx::query("UPDATE observers SET status = 'paused' WHERE id = $1")
            .bind(observer.id)
            .execute(db.pool())
            .await
            .unwrap();
        let seen = eventually(|| async {
            !ours(
                &db.cached_active_observers(org_id).await.unwrap(),
                observer.id,
            )
        })
        .await;
        assert!(seen, "the paused observer is dropped");
    }

    // Usage counters move on every model call; they must not churn the cache,
    // while a configuration edit of the same row does notify.
    #[tokio::test]
    async fn agent_usage_counters_do_not_notify_but_edits_do() {
        let db = StorageBackend::test_database();
        let org_id = everruns_core::DEFAULT_ORG_ID;
        let harness = db
            .create_harness(org_id, harness_row("agent-host"))
            .await
            .unwrap();
        let agent_id = everruns_contracts::typed_id::AgentId::new();
        db.create_agent_with_id(
            org_id,
            agent_id,
            crate::platform_chat_agent::definition(harness.id, agent_id),
        )
        .await
        .unwrap()
        .unwrap();
        let url = db.database().test_database().unwrap().url().to_string();
        let mut listener = sqlx::postgres::PgListener::connect(&url).await.unwrap();
        listener
            .listen(crate::storage::CONFIG_ROWS_CHANNEL)
            .await
            .unwrap();

        db.increment_agent_usage(agent_id.uuid(), 10, 5, 0, 0, 0.0, 0.0, 0.0)
            .await
            .unwrap();
        let delta = crate::storage::AgentUsageDelta {
            input_tokens: 10,
            ..Default::default()
        };
        db.add_agent_usage_batch(&[(agent_id.uuid(), delta)])
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), listener.recv())
                .await
                .is_err(),
            "a usage counter write sends no notification"
        );

        sqlx::query("UPDATE agents SET description = 'edited' WHERE id = $1")
            .bind(agent_id.uuid())
            .execute(db.pool())
            .await
            .unwrap();
        let edit = tokio::time::timeout(std::time::Duration::from_secs(10), listener.recv())
            .await
            .expect("the edit notifies")
            .unwrap();
        assert_eq!(edit.payload(), format!("agent:{}", agent_id.uuid()));
    }

    // A turn updates its session's status and counters many times; only an
    // edit of the session's configuration columns notifies, and the edit is
    // read back.
    #[tokio::test]
    async fn session_turn_updates_do_not_notify_but_configuration_edits_do() {
        let db = StorageBackend::test_database();
        listening(&db).await;
        let org_id = everruns_core::DEFAULT_ORG_ID;
        let session_id = db.create_test_session().await;
        let read = db
            .get_session_config(org_id, session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.capabilities, serde_json::json!([]));
        assert!(
            db.get_session_config(org_id + 1, session_id)
                .await
                .unwrap()
                .is_none()
        );
        let url = db.database().test_database().unwrap().url().to_string();
        let mut listener = sqlx::postgres::PgListener::connect(&url).await.unwrap();
        listener
            .listen(crate::storage::CONFIG_ROWS_CHANNEL)
            .await
            .unwrap();

        sqlx::query(
            "UPDATE sessions SET status = 'active', total_input_tokens = total_input_tokens + 1 \
             WHERE id = $1",
        )
        .bind(session_id.uuid())
        .execute(db.pool())
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), listener.recv())
                .await
                .is_err(),
            "a turn's session update sends no notification"
        );

        let capabilities = serde_json::json!([{ "ref": "web_fetch" }]);
        sqlx::query("UPDATE sessions SET capabilities = $2 WHERE id = $1")
            .bind(session_id.uuid())
            .bind(&capabilities)
            .execute(db.pool())
            .await
            .unwrap();
        let edit = tokio::time::timeout(std::time::Duration::from_secs(10), listener.recv())
            .await
            .expect("the edit notifies")
            .unwrap();
        assert_eq!(edit.payload(), format!("session:{}", session_id.uuid()));
        let seen = eventually(|| async {
            db.get_session_config(org_id, session_id)
                .await
                .unwrap()
                .is_some_and(|row| row.capabilities == capabilities)
        })
        .await;
        assert!(seen, "the edited session configuration is read back");
    }

    // A legacy worker must be refused once the floor commits, even though
    // every server had cached "no floor".
    #[tokio::test]
    async fn setting_the_ingress_floor_is_read_back() {
        let db = StorageBackend::test_database();
        listening(&db).await;
        assert_eq!(db.worker_ingress_minimum_version().await.unwrap(), None);
        assert_eq!(db.worker_ingress_minimum_version().await.unwrap(), None);

        sqlx::query("INSERT INTO worker_ingress_protection_floor (minimum_version) VALUES (1)")
            .execute(db.pool())
            .await
            .unwrap();
        let seen =
            eventually(|| async { db.worker_ingress_minimum_version().await.unwrap() == Some(1) })
                .await;
        assert!(seen, "the new floor is read back");

        sqlx::query("UPDATE worker_ingress_protection_floor SET minimum_version = 2")
            .execute(db.pool())
            .await
            .unwrap();
        let seen =
            eventually(|| async { db.worker_ingress_minimum_version().await.unwrap() == Some(2) })
                .await;
        assert!(seen, "the raised floor is read back");
    }

    fn harness_row(name: &str) -> CreateHarnessRow {
        CreateHarnessRow {
            localizations: Default::default(),
            name: name.to_string(),
            display_name: None,
            icon: None,
            description: None,
            intro_markdown: None,
            short_description: None,
            starters: serde_json::json!([]),
            system_prompt: Some("before".to_string()),
            parent_harness_id: None,
            default_model_id: None,
            tags: vec![],
            initial_files: serde_json::json!([]),
            mcp_servers: serde_json::json!({}),
            network_access: None,
            embedder_metadata: serde_json::json!({}),
            is_built_in: false,
        }
    }
}
