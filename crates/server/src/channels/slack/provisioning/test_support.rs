//! Fixtures for Slack app provisioning tests, here and in the HTTP API's.

use std::sync::Arc;

use wiremock::MockServer;

use super::SlackApiProvisioner;
use crate::storage::{EncryptionService, SlackGrantKind, StorageBackend, UpsertOrgSlackConnection};

pub fn encryption() -> Arc<EncryptionService> {
    Arc::new(
        EncryptionService::new("test:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
            .expect("test encryption"),
    )
}

pub fn provisioner(server: &MockServer) -> (SlackApiProvisioner, Arc<StorageBackend>) {
    let db = Arc::new(StorageBackend::test_database());
    (
        SlackApiProvisioner::with_api_base(db.clone(), encryption(), &server.uri())
            .expect("provisioner"),
        db,
    )
}

pub fn stored(
    org_id: i64,
    team_id: &str,
    expires_in: chrono::Duration,
) -> UpsertOrgSlackConnection {
    let encryption = encryption();
    UpsertOrgSlackConnection {
        org_id,
        team_id: team_id.to_string(),
        team_name: None,
        access_token_encrypted: encryption.encrypt_string("access").unwrap(),
        refresh_token_encrypted: encryption.encrypt_string("refresh").unwrap(),
        access_token_expires_at: chrono::Utc::now() + expires_in,
        grant_kind: SlackGrantKind::ConfigToken,
    }
}
