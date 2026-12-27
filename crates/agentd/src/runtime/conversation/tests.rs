//! In-process component test: real signed MCP request, fixture host transport.
use super::*;
use crate::cluster::controller_fixture::Fixture;
use serde_json::json;
#[tokio::test]
async fn exact_input_actor_and_reply_reference_cross_named_service() {
    let fixture = Fixture::new(
        "messenger",
        "https://93.184.215.14/messenger",
        &[(
            SEND_CONVERSATION_TOOL,
            json!({"status":"delivered","delivery":{"platform":"fixture","channel":"room","message_ref":"receipt"}}),
        )],
    );
    let input = MessageId::new();
    let session = SessionId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(input, "original-person".into());
    let sender = Sender {
        material: fixture.material.clone(),
        session,
        binding: Binding {
            name: "messenger".into(),
            url: "https://93.184.215.14/messenger".into(),
        },
    };
    let delivery = sender
        .send(
            "answer",
            &[OutgoingFile {
                path: "/proof.txt".into(),
                filename: "proof.txt".into(),
                content: b"proof".to_vec(),
            }],
            input,
            "call-1",
            Some("123.45"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivery.message_ref, "receipt");
    let asked = fixture.asked.lock();
    let (_, body, actor) = &asked[0];
    assert_eq!(body["reply_to"], "123.45");
    assert_eq!(body["tool_call_id"], "call-1");
    assert_eq!(body["files"][0]["content_base64"], "cHJvb2Y=");
    assert_eq!(actor.as_ref().unwrap().sub, "original-person");
    assert_eq!(
        fixture.turns.lock()[0].as_deref(),
        Some(input.uuid().to_string().as_str())
    );
    for forbidden in [
        "session",
        "session_id",
        "org",
        "actor",
        "input",
        "input_message_id",
        "channel",
        "destination",
    ] {
        assert!(body.get(forbidden).is_none());
    }
}
#[tokio::test]
async fn refused_or_malformed_receipt_does_not_fall_back_to_local_delivery() {
    for answer in [
        json!({"status":"refused","message":"untrusted reference"}),
        json!({"status":"uncertain","message":"timeout"}),
        json!({"outcome":"not a receipt"}),
    ] {
        let f = Fixture::new(
            "messenger",
            "https://93.184.215.14/messenger",
            &[(SEND_CONVERSATION_TOOL, answer)],
        );
        let sender = Sender {
            material: f.material.clone(),
            session: SessionId::new(),
            binding: Binding {
                name: "messenger".into(),
                url: "https://93.184.215.14/messenger".into(),
            },
        };
        assert!(
            sender
                .send("answer", &[], MessageId::new(), "call", None)
                .await
                .is_err()
        );
        assert_eq!(f.asked.lock().len(), 1, "one attempt only");
    }
}
