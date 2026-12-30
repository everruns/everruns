//! Work for a v2 session never reaches the platform's workers: a message
//! that arrives while the data plane is still creating the session, and a
//! schedule fire from the control plane's own scheduler, both go to the data
//! plane (prod 2026-12-05: both ran a v2 session's work on v1).

use super::*;
use everruns_contracts::typed_id::{MessageId, SessionId};

// Keep routing-specific synchronization here; other stub cases leave it unset.
#[derive(Default)]
pub(super) struct CreateGate {
    entered: tokio::sync::Notify,
    first_unknown: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl CreateGate {
    pub(super) async fn hold_create(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

pub(super) fn answer_unknown_session(seen: &mut Seen) {
    seen.unknown_session_answers -= 1;
    if let Some(gate) = &seen.create_gate {
        gate.first_unknown.notify_one();
    }
}

async fn new_session(cp: &ControlPlane) -> (SessionId, everruns_contracts::typed_id::HarnessId) {
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    (cp.db.create_session(row).await.unwrap().id, harness)
}

fn trigger_origin() -> everruns_core::message::MessageOrigin {
    everruns_core::message::MessageOrigin::new(
        everruns_core::message::MessageOriginKind::AgentTrigger,
    )
    .with_source_id("trigger_1".to_string())
    .with_name("Dependabot alert")
}

/// Four deliveries of one trigger arrived within 0.4 s; the ones that found
/// the session while its create was running took the platform's workers.
#[tokio::test]
async fn a_message_during_the_create_goes_to_the_data_plane_and_waits_for_it() {
    let (cp, seen, _) = control_plane().await;
    let (id, harness) = new_session(&cp).await;
    let gate = Arc::new(CreateGate::default());
    {
        let mut seen = seen.lock();
        seen.create_gate = Some(gate.clone());
        // The shard has not created it yet when the message lands.
        seen.unknown_session_answers = 2;
    }
    let origin = trigger_origin();
    let run = sessions::TriggerRun {
        org_id: ORG,
        session: id,
        key: Some("trigger_1:delivery_2".into()),
        text: "a new alert",
        origin: &origin,
        before_model: None,
        person: None,
    };
    let (created, admitted) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            Box::pin(sessions::created(&cp, ORG, id, harness, None, &[], None)),
            async {
                // The create request entered the stub, which cannot answer
                // until admission reaches the unknown-session branch.
                gate.entered.notified().await;
                assert!(
                    sessions::runs_on_data_plane(&cp, ORG, id).await.unwrap(),
                    "marked as the data plane's while the create runs"
                );
                assert!(seen.lock().sessions.is_empty(), "create is still held");
                let (admitted, ()) = tokio::join!(Box::pin(run.admit(&cp)), async {
                    gate.first_unknown.notified().await;
                    assert!(
                        seen.lock().sessions.is_empty(),
                        "message preceded the create response"
                    );
                    gate.release.notify_one();
                });
                admitted
            }
        )
    })
    .await
    .expect("create/message rendezvous completed within the fixture bound");
    created.unwrap();
    assert!(admitted.unwrap(), "the data plane took the message");
    let seen = seen.lock();
    assert_eq!(
        seen.unknown_session_answers, 0,
        "asked again until it was there"
    );
    assert_eq!(seen.messages.len(), 1);
    assert_eq!(seen.messages[0].1, id.to_string());
}

/// A gateway that keeps answering "session not found" fails the message
/// after the waits run out, instead of holding it forever.
#[tokio::test]
async fn a_session_the_data_plane_never_has_fails_the_message() {
    let (cp, seen, _) = control_plane().await;
    let (id, harness) = new_session(&cp).await;
    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    seen.lock().unknown_session_answers = u32::MAX;
    let origin = trigger_origin();
    let error = sessions::TriggerRun {
        org_id: ORG,
        session: id,
        key: None,
        text: "a new alert",
        origin: &origin,
        before_model: None,
        person: None,
    }
    .admit(&cp)
    .await
    .unwrap_err();
    assert!(
        format!("{error:?}").contains("session not found"),
        "{error:?}"
    );
    let seen = seen.lock();
    assert_eq!(
        u32::MAX - seen.unknown_session_answers,
        1 + super::super::SESSION_CREATING_RETRIES_MS.len() as u32
    );
    assert!(seen.messages.is_empty());
}

/// A refused create keeps its mark (records are never purged), saying the
/// session was never created.
#[tokio::test]
async fn a_refused_create_is_marked_not_created() {
    let (cp, seen, _) = control_plane().await;
    let (id, harness) = new_session(&cp).await;
    seen.lock().create_refused = true;
    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap_err();
    let status: String =
        sqlx::query_scalar("SELECT status FROM dp_session_summaries WHERE session_id = $1")
            .bind(id.to_string())
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(status, "not_created");
    assert!(seen.lock().sessions.is_empty());
}

/// A schedule fire for a v2 session goes to its data plane under the id the
/// scheduler recorded; a v1 session's fire is left to the scheduler.
#[tokio::test]
async fn a_schedule_fire_for_a_v2_session_goes_to_the_data_plane() {
    let (cp, seen, _) = control_plane().await;
    let (id, harness) = new_session(&cp).await;
    let origin = everruns_core::message::MessageOrigin::new(
        everruns_core::message::MessageOriginKind::Schedule,
    )
    .with_source_id("sched_1".to_string());
    let message = MessageId::new();
    let metadata = json!({ "schedule_id": "sched_1" });
    let fire = || {
        sessions::scheduled_fire(
            &cp,
            ORG,
            id,
            message,
            "check the duties",
            &origin,
            metadata.clone(),
        )
    };
    // Not on the data plane: the scheduler starts it on the workers.
    assert!(!fire().await.unwrap());
    assert!(seen.lock().messages.is_empty());

    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    assert!(fire().await.unwrap());
    let seen = seen.lock();
    assert_eq!(seen.messages.len(), 1);
    let (org, session, body) = &seen.messages[0];
    assert_eq!(org, &org_public(ORG));
    assert_eq!(session, &id.to_string());
    assert_eq!(body["id"], json!(message));
    assert_eq!(body["text"], "check the duties");
    assert_eq!(body["origin"]["kind"], "schedule", "{body}");
    assert_eq!(body["metadata"]["schedule_id"], "sched_1");
}

/// An agent trigger's run on a v2 session goes to the data plane under the
/// trigger's origin, with an id a retried dispatch repeats; a v1 session is
/// left to the ordinary path, and a saved script's run carries its script.
#[tokio::test]
async fn a_trigger_run_on_a_v2_session_goes_to_the_data_plane() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    let origin = everruns_core::message::MessageOrigin::new(
        everruns_core::message::MessageOriginKind::AgentTrigger,
    )
    .with_source_id("trigger_1".to_string())
    .with_name("Schedule");
    let script: everruns_contracts::runtime::saved_scripts::ScriptRun =
        serde_json::from_value(json!({ "script": "triage" })).unwrap();
    let run = |script: Option<&everruns_contracts::runtime::saved_scripts::ScriptRun>| {
        sessions::TriggerRun {
            org_id: ORG,
            session: id,
            key: Some("trigger_1:request_1".into()),
            text: "check the queue",
            origin: &origin,
            before_model: script
                .and_then(everruns_contracts::runtime::saved_scripts::ScriptRun::metadata),
            person: None,
        }
    };
    // Not on the data plane yet: the ordinary path takes it.
    assert!(!run(None).admit(&cp).await.unwrap());
    assert!(seen.lock().messages.is_empty());

    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    assert!(run(None).admit(&cp).await.unwrap());
    assert!(run(None).admit(&cp).await.unwrap());
    {
        let seen = seen.lock();
        assert_eq!(seen.messages.len(), 2);
        let (org, session, body) = &seen.messages[0];
        assert_eq!(org, &org_public(ORG));
        assert_eq!(session, &id.to_string());
        assert_eq!(body["text"], "check the queue");
        assert_eq!(body["origin"]["kind"], "agent_trigger", "{body}");
        assert_eq!(
            body["id"], seen.messages[1].2["id"],
            "a retry repeats the id"
        );
    }
    assert!(run(Some(&script)).admit(&cp).await.unwrap());
    let seen = seen.lock();
    let body = &seen.messages[2].2;
    assert_eq!(
        body["metadata"][everruns_contracts::runtime::saved_scripts::SCRIPT_RUN_METADATA_KEY]["script"],
        "triage",
        "{body}"
    );
}
