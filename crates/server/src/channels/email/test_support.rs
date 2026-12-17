//! Fixtures for the email channel's tests, here and in the HTTP API's.

use crate::domains::organizations::record::generate_org_public_id;
use crate::storage::{CreateOrganizationConnectionRow, CreateOrganizationRow, StorageBackend};
use channelkit_agentmail::{EmailEvent, EmailMessage};
use uuid::Uuid;

pub async fn fixture() -> (StorageBackend, i64, Uuid) {
    let db = StorageBackend::test_database();
    let org = db
        .create_organization(CreateOrganizationRow {
            public_id: generate_org_public_id(),
            name: "Email queue test".into(),
            created_by: None,
        })
        .await
        .unwrap()
        .org_id;
    let account = db
        .create_organization_connection(CreateOrganizationConnectionRow {
            org_id: org,
            name: "Test".into(),
            provider: "agentmail_inbox".into(),
            access_token_encrypted: Some(vec![1]),
            ..Default::default()
        })
        .await
        .unwrap();
    let inbox = Uuid::now_v7();
    sqlx::query("INSERT INTO email_inboxes (id,org_id,account_id,provider,provider_inbox_id,address,name,signing_secret_encrypted,enabled) VALUES ($1,$2,$3,'agentmail','support@agentmail.to','support@agentmail.to','test',$4,true)").bind(inbox).bind(org).bind(account.id).bind(vec![1u8]).execute(db.pool()).await.unwrap();
    (db, org, inbox)
}
pub fn event(i: usize) -> EmailEvent {
    EmailEvent {
        event_id: format!("event{i}"),
        event_type: "message.received".into(),
        message: EmailMessage {
            inbox_id: "support@agentmail.to".into(),
            message_id: format!("message{i}"),
            thread_id: format!("thread{i}"),
            from: "alice@example.com".into(),
            subject: "Support".into(),
            preview: "Please help".into(),
            text: Some("Body".into()),
            ..Default::default()
        },
    }
}
