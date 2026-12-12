//! Public transport boundaries must not publish the journal's replay or authority data.
#![allow(clippy::unwrap_used)]
use super::*;
use everruns_core::events::{
    EventContext, EventData, InputMessageData, OutputMessageCompletedData,
};

fn private_message_event(output: bool) -> Event {
    let mut message = if output {
        everruns_core::RuntimeMessage::assistant("visible answer")
    } else {
        everruns_core::RuntimeMessage::user("visible question")
    };
    message.metadata = Some(
        serde_json::from_value(json!({
            "everruns_trusted_provenance":"PRIVATE-ENVELOPE",
            "_channel_id":"PRIVATE-CHANNEL",
            "future_internal":{"token":"PRIVATE-METADATA"},
            "custom":{"customer_reference":"order-1"}
        }))
        .unwrap(),
    );
    message
        .content
        .push(everruns_core::ContentPart::ProviderOpaque(
            everruns_contracts::ProviderOpaqueContent::new(
                "anthropic",
                json!({"signature":"PRIVATE-REPLAY"}),
            ),
        ));
    let data = if output {
        EventData::OutputMessageCompleted(OutputMessageCompletedData::new(message))
    } else {
        EventData::InputMessage(InputMessageData::new(message))
    };
    let mut event = Event::new(SessionId::new(), EventContext::empty(), data);
    event.sequence = Some(7);
    event.metadata = Some(json!({"future_internal":"PRIVATE-EVENT"}));
    event
}

#[test]
fn public_event_and_message_responses_keep_content_without_journal_authority_or_replay() {
    for output in [false, true] {
        let event = private_message_event(output);
        let original = serde_json::to_value(&event).unwrap();
        assert!(original.to_string().contains("PRIVATE-ENVELOPE"));
        assert!(original.to_string().contains("PRIVATE-REPLAY"));
        let response = public_events_response(vec![event.clone()]);
        let row = &response["data"][0];
        assert_eq!(row["id"], original["id"]);
        assert_eq!(row["type"], original["type"]);
        assert_eq!(row["sequence"], 7);
        assert_eq!(
            row["data"]["message"]["id"],
            original["data"]["message"]["id"]
        );
        assert!(row.to_string().contains(if output {
            "visible answer"
        } else {
            "visible question"
        }));
        assert_eq!(
            row["data"]["message"]["metadata"]["custom"]["customer_reference"],
            "order-1"
        );
        assert!(!row.to_string().contains("PRIVATE-"), "{row}");
        let listed = message_of(&event).unwrap();
        assert_eq!(listed["id"], original["data"]["message"]["id"]);
        assert_eq!(
            listed["metadata"]["custom"]["customer_reference"],
            "order-1"
        );
        assert!(!listed.to_string().contains("PRIVATE-"), "{listed}");
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            original,
            "journal input is immutable"
        );
    }
}

#[tokio::test]
async fn durable_and_ephemeral_sse_frames_project_the_public_payload() {
    for durable in [false, true] {
        let mut event = private_message_event(false);
        event.sequence = durable.then_some(7);
        let original = serde_json::to_value(&event).unwrap();
        let stream = futures::stream::iter([Ok::<_, std::convert::Infallible>(
            crate::api::sse_event(&event),
        )]);
        let response = axum::response::sse::Sse::new(stream).into_response();
        let body = axum::body::to_bytes(response.into_body(), 64 << 10)
            .await
            .unwrap();
        let body = std::str::from_utf8(&body).unwrap();
        let field = |name: &str| {
            body.lines()
                .find_map(|line| line.strip_prefix(name))
                .map(str::trim_start)
        };
        assert_eq!(field("event:"), Some("input.message"), "{body}");
        assert!(body.contains("visible question"), "{body}");
        assert_eq!(
            field("id:").map(str::to_owned),
            durable.then(|| event.id.to_string()),
            "{body}"
        );
        assert!(!body.contains("PRIVATE-"), "{body}");
        let data = field("data:").unwrap();
        let public: Value = serde_json::from_str(data).unwrap();
        assert_eq!(public["id"], original["id"]);
        assert_eq!(
            public["data"]["message"]["id"],
            original["data"]["message"]["id"]
        );
        assert_eq!(serde_json::to_value(&event).unwrap(), original);
    }
}
