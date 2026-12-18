//! A v2 session's storage (data plane v2, step 11.6).
//!
//! Decisions:
//! - The values and secrets live on the session's shard, where its agent's
//!   tools read them. The Storage API keeps its one code path, policy and
//!   validation here for both planes; for a v2 session it reads them from
//!   the shard (the `storage` read) and changes them with the `storage`
//!   session command.
//! - THREAT[TM-TENANT]: a person's secret is sealed here with the org's
//!   data key, bound to the session and its name, before it leaves the
//!   control plane; the shard refuses anything else and never returns a
//!   secret's value.
//! - A shard keeps when each key and secret was first set and last changed
//!   (`stamps`); one set before shards kept them shows empty times.
//! - Bound secrets (a secret the platform puts on requests to one URL) are
//!   refused on a v2 session for now: the shard has no egress binding yet.

use everruns_contracts::session_commands;
use std::collections::BTreeMap;

use everruns_contracts::typed_id::SessionId;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::domains::common::*;
use crate::domains::data_plane::session_plane::SessionPlane;
use crate::domains::data_plane::{ControlPlane, org_public};

/// A v2 session's storage as its shard lists it.
#[derive(Debug, Default, Deserialize)]
pub struct Listed {
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    /// When each was first set and last changed, keyed `value:<key>` and
    /// `secret:<name>`; absent for ones set before shards kept times.
    #[serde(default)]
    pub stamps: BTreeMap<String, Stamp>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod import_tests {
    use super::*;
    use crate::domains::data_plane::{HttpDataPlane, Link};
    use crate::storage::{DataPlaneRow, EncryptionService, StorageBackend};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use everruns_contracts::dataplane::LinkCapabilities;
    use everruns_contracts::dataplane_seal as seal;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[tokio::test]
    async fn fork_import_batches_values_and_reseals_secrets_for_the_child_and_propagates_refusal() {
        let requests = Arc::new(parking_lot::Mutex::new(Vec::<Value>::new()));
        let refused = Arc::new(AtomicBool::new(false));
        let seen = requests.clone();
        let reject = refused.clone();
        let app = Router::new()
            .route(
                "/v1/capabilities",
                get(|| async { Json(LinkCapabilities::data_plane()) }),
            )
            .route(
                "/v1/namespaces/{org}/sessions/{session}/commands/storage-batch",
                post(move |Json(body): Json<Value>| {
                    let seen = seen.clone();
                    let reject = reject.clone();
                    async move {
                        seen.lock().push(body);
                        (
                            if reject.load(Ordering::SeqCst) {
                                axum::http::StatusCode::CONFLICT
                            } else {
                                axum::http::StatusCode::OK
                            },
                            Json(json!(true)),
                        )
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let db = Arc::new(StorageBackend::test_database());
        let encryption = Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        );
        let key = seal::random_key();
        db.dp_upsert_data_plane("imports", &url, &url)
            .await
            .unwrap();
        db.dp_insert_org(2, "imports", "key-id", &encryption.encrypt(&key).unwrap())
            .await
            .unwrap();
        let cp = ControlPlane::new(db, Some(encryption), Link::default());
        let child = SessionId::new();
        let target = PlaneStorage {
            plane: SessionPlane {
                plane: Box::new(HttpDataPlane::new(
                    DataPlaneRow {
                        data_plane_id: "imports".into(),
                        url: url.clone(),
                        admin_url: url,
                    },
                    &cp.link,
                    cp.http.clone(),
                )),
                org: org_public(2),
                session: child,
            },
            cp,
            org_id: 2,
        };
        let values = (0..10)
            .map(|i| (format!("key-{i}"), format!("value-{i}")))
            .collect();
        let secrets = (0..10)
            .map(|i| (format!("secret-{i}"), format!("private-token-{i}")))
            .collect();
        target.import(values, secrets).await.unwrap();
        {
            let requests = requests.lock();
            assert_eq!(requests.len(), 1);
            let ops = requests[0]["operations"].as_array().unwrap();
            assert_eq!(ops.len(), 20);
            let wrong_session = SessionId::new();
            for i in 0..10 {
                let name = format!("secret-{i}");
                let op = ops.iter().find(|op| op["name"] == name).unwrap();
                let sealed = op["sealed"].as_str().unwrap();
                assert_eq!(
                    seal::open_session_secret(
                        &key,
                        "key-id",
                        &org_public(2),
                        &child.to_string(),
                        &name,
                        sealed
                    )
                    .unwrap(),
                    format!("private-token-{i}")
                );
                assert!(
                    seal::open_session_secret(
                        &key,
                        "key-id",
                        &org_public(2),
                        &wrong_session.to_string(),
                        &name,
                        sealed
                    )
                    .is_err()
                );
                assert!(
                    !requests[0]
                        .to_string()
                        .contains(&format!("private-token-{i}"))
                );
            }
        }
        refused.store(true, Ordering::SeqCst);
        assert!(
            target
                .import(
                    BTreeMap::from([("key".into(), "v".into())]),
                    BTreeMap::new()
                )
                .await
                .is_err()
        );
        server.abort();
    }
}

/// When a value or secret was first set and last changed (RFC 3339).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Stamp {
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

impl Listed {
    /// A value's times, empty when the shard has none.
    pub fn value_stamp(&self, key: &str) -> Stamp {
        self.stamps
            .get(&format!("value:{key}"))
            .cloned()
            .unwrap_or_default()
    }

    /// A secret's times, empty when the shard has none.
    pub fn secret_stamp(&self, name: &str) -> Stamp {
        self.stamps
            .get(&format!("secret:{name}"))
            .cloned()
            .unwrap_or_default()
    }
}

/// One of an org's sessions on its data plane, for its storage.
pub struct PlaneStorage {
    plane: SessionPlane,
    cp: ControlPlane,
    org_id: i64,
}

impl PlaneStorage {
    /// `session`'s storage when it runs on a data plane.
    pub async fn of(ctx: &Ctx, session: SessionId) -> Result<Option<Self>, CommandError> {
        Self::on(&ctx.db, ctx.org_id(), session)
            .await
            .map_err(CommandError::internal)
    }

    /// [`PlaneStorage::of`] for `org_id`.
    pub async fn on(
        db: &std::sync::Arc<crate::storage::StorageBackend>,
        org_id: i64,
        session: SessionId,
    ) -> anyhow::Result<Option<Self>> {
        let cp = ControlPlane::from_env(db.clone());
        let plane = SessionPlane::with(&cp, org_id, session).await?;
        Ok(plane.map(|plane| Self { plane, cp, org_id }))
    }

    /// The session itself on its data plane.
    pub fn plane(&self) -> &SessionPlane {
        &self.plane
    }

    /// The session's values and secret names.
    pub async fn listed(&self) -> Result<Listed, CommandError> {
        let value = self
            .plane
            .read(&session_commands::STORAGE_READ)
            .await
            .map_err(CommandError::internal)?;
        serde_json::from_value(value).map_err(|e| CommandError::internal(e.into()))
    }

    /// One value, if set.
    pub async fn value(&self, key: &str) -> Result<Option<String>, CommandError> {
        Ok(self.listed().await?.values.remove(key))
    }

    pub async fn set_value(&self, key: &str, value: &str) -> Result<(), CommandError> {
        self.change(json!({ "kind": "set_value", "key": key, "value": value }))
            .await
            .map(|_| ())
    }

    pub async fn delete_value(&self, key: &str) -> Result<bool, CommandError> {
        self.change(json!({ "kind": "delete_value", "key": key }))
            .await
            .map(|v| v.as_bool().unwrap_or(false))
    }

    /// The org's data key and its id.
    async fn data_key(
        &self,
    ) -> Result<(everruns_contracts::dataplane_seal::Key, String), CommandError> {
        let org = self
            .cp
            .db
            .dp_org(self.org_id)
            .await
            .map_err(CommandError::internal)?
            .ok_or_else(|| {
                CommandError::internal(anyhow::anyhow!("the org is not on a data plane"))
            })?;
        let key = self.cp.data_key(&org).map_err(CommandError::internal)?;
        Ok((key, org.data_key_id))
    }

    /// The session's secrets, opened: what a fork copies, and the
    /// sandbox's state (`domains/session_sandbox/plane.rs`). Only the
    /// control plane holds the org's data key; the shard hands them over
    /// sealed.
    pub async fn secrets(&self) -> Result<BTreeMap<String, String>, CommandError> {
        #[derive(Deserialize)]
        struct Stored {
            #[serde(default)]
            secrets: BTreeMap<String, String>,
        }
        let read = self
            .plane
            .read(&session_commands::SECRETS)
            .await
            .map_err(CommandError::internal)?;
        let stored: Stored =
            serde_json::from_value(read).map_err(|e| CommandError::internal(e.into()))?;
        if stored.secrets.is_empty() {
            return Ok(BTreeMap::new());
        }
        let (key, key_id) = self.data_key().await?;
        let org = org_public(self.org_id);
        let session = self.plane.session.to_string();
        stored
            .secrets
            .into_iter()
            .map(|(name, sealed)| {
                everruns_contracts::dataplane_seal::open_session_secret(
                    &key, &key_id, &org, &session, &name, &sealed,
                )
                .map(|plain| (name, plain))
                .map_err(|e| CommandError::internal(anyhow::anyhow!(e.to_string())))
            })
            .collect()
    }

    /// Seal `value` for this session and `name`, and store it.
    pub async fn set_secret(&self, name: &str, value: &str) -> Result<(), CommandError> {
        let (key, key_id) = self.data_key().await?;
        let sealed = everruns_contracts::dataplane_seal::seal_session_secret(
            &key,
            &key_id,
            &org_public(self.org_id),
            &self.plane.session.to_string(),
            name,
            value,
        )
        .map_err(|e| CommandError::internal(anyhow::anyhow!(e.to_string())))?;
        self.change(json!({ "kind": "set_secret", "name": name, "sealed": sealed }))
            .await
            .map(|_| ())
    }

    /// Copy fork storage in bounded requests, sealing secrets for the child.
    pub(crate) async fn import(
        &self,
        values: BTreeMap<String, String>,
        secrets: BTreeMap<String, String>,
    ) -> Result<(), CommandError> {
        let mut seeder =
            crate::domains::data_plane::storage_batches::StorageSeeder::new(&self.plane);
        for (key, value) in values {
            seeder
                .value(key, value)
                .await
                .map_err(CommandError::internal)?;
        }
        if !secrets.is_empty() {
            let (key, key_id) = self.data_key().await?;
            let org = org_public(self.org_id);
            let session = self.plane.session.to_string();
            for (name, value) in secrets {
                let sealed = everruns_contracts::dataplane_seal::seal_session_secret(
                    &key, &key_id, &org, &session, &name, &value,
                )
                .map_err(|e| CommandError::internal(anyhow::anyhow!(e.to_string())))?;
                seeder
                    .secret(name, sealed)
                    .await
                    .map_err(CommandError::internal)?;
            }
        }
        seeder.finish().await.map_err(CommandError::internal)
    }

    pub async fn delete_secret(&self, name: &str) -> Result<bool, CommandError> {
        self.change(json!({ "kind": "delete_secret", "name": name }))
            .await
            .map(|v| v.as_bool().unwrap_or(false))
    }

    async fn change(&self, op: Value) -> Result<Value, CommandError> {
        self.plane
            .command(&session_commands::STORAGE, &op)
            .await
            .map_err(CommandError::internal)
    }
}
