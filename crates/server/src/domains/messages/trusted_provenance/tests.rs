//! Cryptographic boundary tests, independent of transport admission filtering.
use super::*;
fn key(id: &str, byte: u8) -> String {
    format!("{id}:{}", B64.encode([byte; 32]))
}
fn fixture(encryption: &EncryptionService) -> EventRow {
    let session = SessionId::new();
    let message = MessageId::new();
    let content = json!([{"type":"text","text":"hello"}]);
    let metadata = json!({"_channel_id":"achn_original","slack_channel":"C_ORIGINAL","slack_ts":"123.4","slack_thread_ts":"123.4"});
    let provenance = json!({"initiator":{"type":"channel","channel_id":"achn_original"}});
    let stamp = seal_unretained(
        encryption,
        Input {
            org: 7,
            session,
            message,
            parts: &content,
            metadata: &metadata,
            actor: &Value::Null,
        },
        &provenance,
    )
    .unwrap();
    let mut metadata = metadata;
    metadata[KEY] = stamp;
    EventRow {
        id: everruns_contracts::typed_id::EventId::new(),
        session_id: session,
        sequence: 1,
        event_type: "input.message".into(),
        ts: chrono::Utc::now(),
        created_at: chrono::Utc::now(),
        context: json!({}),
        data: json!({"message":{"id":message,"content":content,"metadata":metadata}}),
        metadata: None,
        tags: None,
    }
}
#[test]
fn only_cp_sealed_exact_input_recovers_provenance() {
    let encryption = EncryptionService::new(&key("old", 7), &[]).unwrap();
    let row = fixture(&encryption);
    assert_eq!(
        open(Some(&encryption), 7, &row).unwrap()["initiator"]["channel_id"],
        "achn_original"
    );
    assert!(open(None, 7, &row).is_none());
    assert!(open(Some(&encryption), 8, &row).is_none());
    let other = EncryptionService::new(&key("other", 9), &[]).unwrap();
    assert!(open(Some(&other), 7, &row).is_none());
    let mut copied = row.clone();
    copied.session_id = SessionId::new();
    assert!(open(Some(&encryption), 7, &copied).is_none());
    for (pointer, changed) in [
        ("/message/id", json!(MessageId::new())),
        ("/message/content/0/text", json!("changed")),
        ("/message/metadata/slack_channel", json!("C_OTHER")),
        ("/message/metadata/slack_thread_ts", json!("999.9")),
        (
            "/message/metadata/everruns_trusted_provenance",
            json!({"initiator":{"type":"channel","channel_id":"achn_original"}}),
        ),
    ] {
        let mut changed_row = row.clone();
        *changed_row.data.pointer_mut(pointer).unwrap() = changed;
        assert!(
            open(Some(&encryption), 7, &changed_row).is_none(),
            "{pointer}"
        );
    }
    let mut changed = row.clone();
    changed.data["message"]["external_actor"] = json!({"actor_id":"someone-else"});
    assert!(open(Some(&encryption), 7, &changed).is_none());
    let mut changed = row.clone();
    changed.data["message"]["metadata"]["everruns_origin"] = json!({"kind":"task_wake"});
    assert!(open(Some(&encryption), 7, &changed).is_none());
}
#[test]
fn retained_kek_opens_existing_input_after_rotation() {
    let old = key("old", 7);
    let new = key("new", 8);
    let encryption = EncryptionService::new(&old, &[]).unwrap();
    let row = fixture(&encryption);
    let rotated = EncryptionService::new(&new, &[&old]).unwrap();
    assert!(open(Some(&rotated), 7, &row).is_some());
}
#[test]
fn client_cannot_supply_the_envelope_through_cp_message_metadata() {
    let mut metadata = Some(std::collections::HashMap::from([
        (KEY.into(), json!("copied-envelope")),
        ("label".into(), json!("retained")),
    ]));
    everruns_core::message::strip_reserved_message_metadata(&mut metadata);
    assert!(!metadata.as_ref().unwrap().contains_key(KEY));
    assert_eq!(metadata.unwrap()["label"], "retained");
}
