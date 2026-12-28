//! A v2 session's public message send keeps the client's metadata
//! (EVE-1367): Platform Chat reads the page beside it from the message's
//! `page_context`, so a send that drops it leaves page tools unusable.
//! Reserved keys stay server-owned, and `client_message_id` makes a
//! retried send the same message.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use serde_json::{Value, json};
use support::Fleet;

fn input_messages(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|event| event["type"] == "input.message")
        .map(|event| event["data"]["message"].clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sent_message_keeps_its_metadata_without_reserved_keys() {
    let fleet = Fleet::start().await;
    let session = fleet.create("echo").await;
    let path = format!("/v1/sessions/{session}/messages");

    let (status, _, sent) = fleet
        .post_once(
            &path,
            json!({
                "message": { "role": "user", "content": [{ "type": "text", "text": "edit this" }] },
                "controls": { "reasoning": { "effort": "low" } },
                "metadata": {
                    "page_context": { "route": "/agents/a", "draft": { "binding": "b1" } },
                    "everruns_trusted_provenance": "forged",
                },
            }),
        )
        .await;
    assert_eq!(status, 201, "{sent}");
    assert!(
        sent["metadata"]
            .get("everruns_trusted_provenance")
            .is_none()
    );

    let messages = input_messages(&fleet.events(&session).await);
    let message = messages.last().expect("the admitted message");
    assert_eq!(message["controls"]["reasoning"]["effort"], "low");
    assert_eq!(
        message["metadata"]["page_context"]["draft"]["binding"], "b1",
        "{message}"
    );
    assert!(
        message["metadata"]
            .get("everruns_trusted_provenance")
            .is_none(),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_message_id_names_the_message() {
    let fleet = Fleet::start().await;
    let session = fleet.create("echo").await;
    let path = format!("/v1/sessions/{session}/messages");
    let body = json!({
        "message": { "role": "user", "content": [{ "type": "text", "text": "once" }] },
        "client_message_id": "0199d0f2-6c1e-7a3b-9f00-1a2b3c4d5e6f",
    });

    let (first_status, _, first) = fleet.post_once(&path, body.clone()).await;
    let (second_status, _, second) = fleet.post_once(&path, body).await;
    assert!(first_status < 300, "{first}");
    assert!(second_status < 300 || second_status == 409, "{second}");
    if second_status < 300 {
        assert_eq!(first["id"], second["id"]);
    }

    let events = fleet.events(&session).await;
    let messages = input_messages(&events);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message["content"][0]["text"] == "once")
            .count(),
        1,
        "a retried send is admitted once: {messages:?}"
    );
}
