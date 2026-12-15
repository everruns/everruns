//! Bounded storage imports shared by moves and forks. Secrets arrive sealed.

use everruns_contracts::session_commands::{
    STORAGE, STORAGE_BATCH_MAX_BYTES, STORAGE_BATCH_MAX_OPERATIONS,
};
use serde_json::{Value, json};

use super::session_plane::{SessionPlane, json_len};

pub(crate) struct StorageSeeder<'a> {
    plane: &'a SessionPlane,
    operations: Vec<Value>,
    bytes: usize,
}

impl<'a> StorageSeeder<'a> {
    pub(crate) fn new(plane: &'a SessionPlane) -> Self {
        Self {
            plane,
            operations: Vec::new(),
            bytes: 17,
        }
    }

    pub(crate) async fn push(&mut self, op: Value) -> anyhow::Result<()> {
        // Count encoded JSON, including escaping. An individually valid value
        // can exceed the batch budget after escaping; preserve its old path.
        let bytes = json_len(&op) + 1;
        if bytes + 17 > STORAGE_BATCH_MAX_BYTES {
            self.flush().await?;
            self.plane.command(&STORAGE, &op).await?;
            return Ok(());
        }
        if self.operations.len() == STORAGE_BATCH_MAX_OPERATIONS
            || self.bytes + bytes > STORAGE_BATCH_MAX_BYTES
        {
            self.flush().await?;
        }
        self.bytes += bytes;
        self.operations.push(op);
        Ok(())
    }

    async fn flush(&mut self) -> anyhow::Result<()> {
        if self.operations.is_empty() {
            return Ok(());
        }
        self.plane
            .plane
            .session_storage_batch(&self.plane.org, self.plane.session, &self.operations)
            .await?;
        self.operations.clear();
        self.bytes = 17;
        Ok(())
    }

    pub(crate) async fn finish(mut self) -> anyhow::Result<()> {
        self.flush().await
    }

    pub(crate) async fn value(&mut self, key: String, value: String) -> anyhow::Result<()> {
        self.push(json!({ "kind": "set_value", "key": key, "value": value }))
            .await
    }

    pub(crate) async fn secret(&mut self, name: String, sealed: String) -> anyhow::Result<()> {
        self.push(json!({ "kind": "set_secret", "name": name, "sealed": sealed }))
            .await
    }
}
