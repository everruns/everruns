//! Actual CP stamp storage and shared admission kernel; PostgreSQL is also the
//! DEV/test backend, so concurrency and rollback use the production repository.
use super::*;
use crate::storage::StorageBackend;
use everruns_core::session_commands::{
    CommandReceipt, CommandView, SessionCommand, fingerprint_digest, prepare,
};

#[derive(Clone)]
struct Fixture {
    org: i64,
    session: SessionId,
    message: MessageId,
    parts: Value,
    metadata: Value,
    actor: Value,
    provenance: Value,
}
impl Fixture {
    async fn new(db: &StorageBackend) -> Self {
        Self {
            org: everruns_core::DEFAULT_ORG_ID,
            session: db.create_test_session().await,
            message: MessageId::new(),
            parts: json!([{"type":"text","text":"hello"}]),
            metadata: json!({"source":"channel","slack_channel":"C_ORIGINAL"}),
            actor: Value::Null,
            provenance: json!({"initiator":{"type":"channel","channel_id":"achn_original"}}),
        }
    }
    fn input(&self) -> Input<'_> {
        Input {
            org: self.org,
            session: self.session,
            message: self.message,
            parts: &self.parts,
            metadata: &self.metadata,
            actor: &self.actor,
        }
    }
    async fn seal(
        &self,
        db: &StorageBackend,
        encryption: &EncryptionService,
    ) -> anyhow::Result<Value> {
        seal(db, encryption, self.input(), &self.provenance).await
    }
    fn command(&self, stamp: Value) -> SessionCommand {
        let mut message = everruns_core::RuntimeMessage::user("");
        message.id = self.message;
        message.content = serde_json::from_value(self.parts.clone()).unwrap();
        message.metadata = serde_json::from_value(self.metadata.clone()).unwrap();
        message
            .metadata
            .get_or_insert_with(Default::default)
            .insert(KEY.into(), stamp);
        message.external_actor = serde_json::from_value(self.actor.clone()).unwrap();
        SessionCommand::Admit {
            message: Box::new(message),
            cancelled: false,
            context: None,
        }
    }
    fn view(&self) -> CommandView {
        let mut view = CommandView::new(self.session, 1_000_000);
        view.binding = Some(json!({"agent":"assistant","build_id":"v1"}));
        view
    }
    fn row(&self, stamp: &Value) -> EventRow {
        let mut metadata = self.metadata.clone();
        metadata[KEY] = stamp.clone();
        EventRow {
            id: everruns_contracts::typed_id::EventId::new(),
            session_id: self.session,
            sequence: 1,
            event_type: "input.message".into(),
            ts: chrono::Utc::now(),
            created_at: chrono::Utc::now(),
            context: json!({}),
            data: json!({"message":{"id":self.message,"content":self.parts,
                "metadata":metadata,"external_actor":self.actor}}),
            metadata: None,
            tags: None,
        }
    }
}
fn encryption() -> EncryptionService {
    EncryptionService::new(&format!("test:{}", B64.encode([7; 32])), &[]).unwrap()
}
fn conflict(error: &anyhow::Error) {
    assert!(
        error
            .downcast_ref::<crate::errors::ConflictError>()
            .is_some(),
        "{error}"
    );
}

#[tokio::test]
async fn concurrent_fresh_cp_sends_share_one_stamp_and_kernel_replays() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let encryption = encryption();
    // Random envelope encryption is unchanged. The receipt, never deterministic
    // GCM or fingerprint normalization, makes production retries stable.
    let random_a = seal_unretained(&encryption, input.input(), &input.provenance).unwrap();
    let random_b = seal_unretained(&encryption, input.input(), &input.provenance).unwrap();
    assert_ne!(random_a, random_b);
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(input.seal(&db, &encryption), input.seal(&db, &encryption))
    })
    .await
    .unwrap();
    let first_stamp = a.unwrap();
    assert_eq!(first_stamp, b.unwrap());
    assert_eq!(
        open(Some(&encryption), input.org, &input.row(&first_stamp)),
        Some(input.provenance.clone())
    );
    let first = prepare(input.command(first_stamp.clone()), input.view()).unwrap();
    let everruns_core::events::EventData::InputMessage(accepted) = &first.events[0].data else {
        panic!("canonical input event");
    };
    assert_eq!(
        accepted.message.metadata.as_ref().unwrap().get(KEY),
        Some(&first_stamp)
    );
    let mut view = input.view();
    view.previous = Some(CommandReceipt {
        fingerprint: fingerprint_digest(&first.fingerprint),
        value: first.reply.clone(),
    });
    let retry = prepare(
        input.command(input.seal(&db, &encryption).await.unwrap()),
        view,
    )
    .unwrap();
    assert!(retry.replay && retry.events.is_empty() && retry.objects.is_empty());
    assert_eq!(retry.reply, first.reply);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn full_binding_rejects_changed_body_metadata_actor_and_cp_authority() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let encryption = encryption();
    let original = input.seal(&db, &encryption).await.unwrap();
    for field in ["parts", "metadata", "actor", "provenance"] {
        let mut changed = input.clone();
        match field {
            "parts" => changed.parts[0]["text"] = json!("other"),
            "metadata" => changed.metadata["slack_channel"] = json!("C_OTHER"),
            "actor" => changed.actor = json!({"source":"slack","actor_id":"other"}),
            "provenance" => changed.provenance["initiator"]["channel_id"] = json!("achn_other"),
            _ => unreachable!(),
        }
        conflict(&changed.seal(&db, &encryption).await.unwrap_err());
    }
    let mut reordered = input.clone();
    reordered.metadata =
        serde_json::from_str(r#"{"slack_channel":"C_ORIGINAL","source":"channel"}"#).unwrap();
    reordered.provenance =
        serde_json::from_str(r#"{"initiator":{"channel_id":"achn_original","type":"channel"}}"#)
            .unwrap();
    assert_eq!(reordered.seal(&db, &encryption).await.unwrap(), original);
    assert_eq!(input.seal(&db, &encryption).await.unwrap(), original);
}

#[tokio::test]
async fn competing_different_authorities_have_only_one_durable_winner() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let mut other = input.clone();
    other.provenance["initiator"]["channel_id"] = json!("achn_other");
    let encryption = encryption();
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(input.seal(&db, &encryption), other.seal(&db, &encryption))
    })
    .await
    .unwrap();
    match (a, b) {
        (Ok(stamp), Err(error)) => {
            conflict(&error);
            assert_eq!(input.seal(&db, &encryption).await.unwrap(), stamp);
        }
        (Err(error), Ok(stamp)) => {
            conflict(&error);
            assert_eq!(other.seal(&db, &encryption).await.unwrap(), stamp);
        }
        result => panic!("one success and one conflict required: {result:?}"),
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn remote_admission_stamp_survives_request_rollback_and_backend_reopen() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let encryption = encryption();
    let mut accepted = None;
    let failed: anyhow::Result<()> = crate::storage::transaction::scope(
        &db,
        async {
            let stamp = input.seal(&db, &encryption).await?;
            let first = prepare(input.command(stamp), input.view()).unwrap();
            accepted = Some(first);
            anyhow::bail!("lost local reply after remote admission");
        },
        |error| error,
    )
    .await;
    assert!(failed.is_err());
    let first = accepted.unwrap();
    // A fresh handle has no process-local receipt map. The original `db` keeps
    // the test database alive; both handles use the same real SQL repository.
    let reopened = StorageBackend::from_database(crate::storage::repositories::Database::new(
        db.pool().clone(),
    ));
    let stamp = input.seal(&reopened, &encryption).await.unwrap();
    let mut view = input.view();
    view.previous = Some(CommandReceipt {
        fingerprint: fingerprint_digest(&first.fingerprint),
        value: first.reply.clone(),
    });
    let replay = prepare(input.command(stamp), view).unwrap();
    assert!(replay.replay && replay.events.is_empty());
    assert_eq!(replay.reply, first.reply);
}

#[tokio::test]
async fn retained_kek_rotation_preserves_exact_stamp_and_never_reencrypts_it() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let old_key = format!("old:{}", B64.encode([7; 32]));
    let new_key = format!("new:{}", B64.encode([9; 32]));
    let old = EncryptionService::new(&old_key, &[]).unwrap();
    let rotated = EncryptionService::new(&new_key, &[old_key.as_str()]).unwrap();
    let third_key = format!("third:{}", B64.encode([11; 32]));
    let twice_rotated =
        EncryptionService::new(&third_key, &[old_key.as_str(), new_key.as_str()]).unwrap();
    let current_only = EncryptionService::new(&third_key, &[]).unwrap();
    let original = input.seal(&db, &old).await.unwrap();
    assert_eq!(input.seal(&db, &rotated).await.unwrap(), original);
    assert_eq!(input.seal(&db, &twice_rotated).await.unwrap(), original);
    assert_eq!(
        open(Some(&twice_rotated), input.org, &input.row(&original)),
        Some(input.provenance.clone())
    );
    assert!(
        input.seal(&db, &current_only).await.is_err(),
        "missing retained KEK must fail before DP send"
    );
    let immutable = crate::storage::EncryptedColumn {
        table: "dp_input_provenance",
        column: "stamp_encrypted",
        id_column: "message_id",
    };
    let error = crate::storage::encryption_rotation::process_table(
        db.pool(),
        &rotated,
        &immutable,
        1,
        false,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("unregistered encrypted column"));
    let replacement = rotated.encrypt(b"not the admitted envelope").unwrap();
    assert!(
        sqlx::query("UPDATE dp_input_provenance SET stamp_encrypted=$1")
            .bind(replacement)
            .execute(db.pool())
            .await
            .is_err()
    );
    assert_eq!(input.seal(&db, &rotated).await.unwrap(), original);
}

#[tokio::test]
async fn namespaces_and_session_lifecycle_do_not_reassign_input_authority() {
    let db = StorageBackend::test_database();
    let input = Fixture::new(&db).await;
    let encryption = encryption();
    let mut wrong = input.clone();
    wrong.org += 1000;
    conflict(&wrong.seal(&db, &encryption).await.unwrap_err());
    wrong = input.clone();
    wrong.session = SessionId::new();
    conflict(&wrong.seal(&db, &encryption).await.unwrap_err());
    let original = input.seal(&db, &encryption).await.unwrap();
    let mut separate = input.clone();
    separate.message = MessageId::new();
    let other_message = separate.seal(&db, &encryption).await.unwrap();
    assert_ne!(other_message, original);
    separate.session = db.create_test_session().await;
    separate.message = input.message;
    assert_ne!(separate.seal(&db, &encryption).await.unwrap(), original);
    sqlx::query("UPDATE sessions SET deleted_at=now() WHERE id=$1")
        .bind(input.session.uuid())
        .execute(db.pool())
        .await
        .unwrap();
    conflict(&input.seal(&db, &encryption).await.unwrap_err());
    let retained: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance WHERE session_id=$1")
            .bind(input.session.uuid())
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(retained, 2, "soft deletion preserves retained proofs");
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(input.session.uuid())
        .execute(db.pool())
        .await
        .unwrap();
    let retained: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance WHERE session_id=$1")
            .bind(input.session.uuid())
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(retained, 0, "hard deletion cascades with the owner");
}

#[tokio::test]
async fn uncommitted_session_cannot_send_an_unowned_external_proof() {
    let db = StorageBackend::test_database();
    let encryption = encryption();
    let failed: anyhow::Result<()> = crate::storage::transaction::scope(
        &db,
        async {
            let input = Fixture::new(&db).await;
            // The raw receipt writer cannot see this uncommitted session, and must
            // fail promptly rather than send externally before ownership commits.
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                input.seal(&db, &encryption),
            )
            .await
            .unwrap()
            .unwrap_err();
            conflict(&error);
            anyhow::bail!("rollback session creation");
        },
        |error| error,
    )
    .await;
    assert!(failed.is_err());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

fn supplied_causal_hint(input: &mut Fixture, trace: &str) -> everruns_core::causal::CausalContext {
    use everruns_core::causal::{CausalContext, TURN_TRACEPARENT_KEY};
    let mut metadata: Option<std::collections::HashMap<String, Value>> =
        serde_json::from_value(input.metadata.clone()).unwrap();
    let context = CausalContext::from_traceparents([trace]);
    context.write_metadata(&mut metadata);
    metadata
        .as_mut()
        .unwrap()
        .insert(TURN_TRACEPARENT_KEY.into(), json!(trace));
    // Exercise the existing CP producer boundary, not an unsanitized input.
    everruns_core::message::strip_reserved_message_metadata(&mut metadata);
    assert!(
        !metadata
            .as_ref()
            .unwrap()
            .contains_key(TURN_TRACEPARENT_KEY)
    );
    assert_eq!(CausalContext::from_metadata(metadata.as_ref()), context);
    input.metadata = serde_json::to_value(metadata).unwrap();
    context
}

#[tokio::test]
async fn sanitized_causal_hint_retry_reuses_cp_stamp_and_original_kernel_admission() {
    use everruns_core::causal::{CAUSAL_LINKS_KEY, CausalContext};
    let db = StorageBackend::test_database();
    let encryption = encryption();
    for only_telemetry in [false, true] {
        let mut input = Fixture::new(&db).await;
        if only_telemetry {
            input.metadata = Value::Null;
        }
        let first_cause = supplied_causal_hint(
            &mut input,
            "00-1234567890abcdef1234567890abcdef-1234567890abcdef-01",
        );
        let stamp = input.seal(&db, &encryption).await.unwrap();
        let first = prepare(input.command(stamp.clone()), input.view()).unwrap();
        let mut retry = input.clone();
        let retry_cause = supplied_causal_hint(
            &mut retry,
            "00-2234567890abcdef1234567890abcdef-2234567890abcdef-01",
        );
        assert_ne!(first_cause, retry_cause);
        assert_ne!(input.metadata, retry.metadata);
        assert_eq!(
            input.command(stamp.clone()).fingerprint(),
            retry.command(stamp.clone()).fingerprint()
        );
        let retry_stamp = retry.seal(&db, &encryption).await.unwrap();
        assert_eq!(
            retry_stamp, stamp,
            "CP must use the kernel's telemetry-only intent identity"
        );
        let mut view = input.view();
        view.previous = Some(CommandReceipt {
            fingerprint: fingerprint_digest(&first.fingerprint),
            value: first.reply.clone(),
        });
        let replay = prepare(retry.command(retry_stamp), view).unwrap();
        assert!(replay.replay && replay.events.is_empty() && replay.objects.is_empty());
        assert_eq!(replay.reply, first.reply);
        let everruns_core::events::EventData::InputMessage(accepted) = &first.events[0].data else {
            panic!("canonical input event");
        };
        assert_eq!(
            CausalContext::from_metadata(accepted.message.metadata.as_ref()),
            first_cause
        );
        assert_eq!(
            open(Some(&encryption), input.org, &input.row(&stamp)),
            Some(input.provenance.clone())
        );
        // A metadata map containing only telemetry has the same business intent
        // as omitted metadata; the original first input remains immutable.
        let metadata = retry.metadata.as_object_mut().unwrap();
        metadata.remove(CAUSAL_LINKS_KEY);
        if metadata.is_empty() {
            retry.metadata = Value::Null;
        }
        assert_eq!(retry.seal(&db, &encryption).await.unwrap(), stamp);
    }
}

#[tokio::test]
async fn telemetry_names_in_business_metadata_or_cp_authority_remain_bound() {
    let db = StorageBackend::test_database();
    let encryption = encryption();
    let mut input = Fixture::new(&db).await;
    input.metadata["custom"] = json!({"everruns.causal_links":"business-original"});
    input.provenance["initiator"]["everruns.causal_links"] = json!("authority-original");
    let original = input.seal(&db, &encryption).await.unwrap();
    let mut changed = input.clone();
    changed.metadata["custom"]["everruns.causal_links"] = json!("business-other");
    conflict(&changed.seal(&db, &encryption).await.unwrap_err());
    changed = input.clone();
    changed.provenance["initiator"]["everruns.causal_links"] = json!("authority-other");
    conflict(&changed.seal(&db, &encryption).await.unwrap_err());
    assert_eq!(input.seal(&db, &encryption).await.unwrap(), original);
}

#[tokio::test]
async fn earlier_exact_input_seal_with_causal_hints_remains_readable() {
    let db = StorageBackend::test_database();
    let encryption = encryption();
    let mut input = Fixture::new(&db).await;
    supplied_causal_hint(
        &mut input,
        "00-1234567890abcdef1234567890abcdef-1234567890abcdef-01",
    );
    let legacy = Envelope {
        domain: DOMAIN.into(),
        org: input.org,
        session: input.session,
        message: input.message,
        digest: digest(&input.parts, &input.metadata, &input.actor).unwrap(),
        provenance: input.provenance.clone(),
    };
    let plaintext = serde_json::to_vec(&canonical(serde_json::to_value(legacy).unwrap())).unwrap();
    let stamp = Value::String(B64.encode(encryption.encrypt(&plaintext).unwrap()));
    let mut row = input.row(&stamp);
    assert_eq!(
        open(Some(&encryption), input.org, &row),
        Some(input.provenance)
    );
    row.data["message"]["metadata"]["slack_channel"] = json!("C_OTHER");
    assert!(open(Some(&encryption), input.org, &row).is_none());
}
