use super::*;

#[test]
fn test_conversion_error_to_tonic_status() {
    let err = ConversionError::MissingField("session_id");
    let status: tonic::Status = err.into();
    assert_eq!(status.code(), tonic::Code::InvalidArgument);
    assert!(
        status
            .message()
            .contains("Missing required field: session_id")
    );

    let err = ConversionError::JsonError(
        serde_json::from_str::<serde_json::Value>("invalid").unwrap_err(),
    );
    let status: tonic::Status = err.into();
    assert_eq!(status.code(), tonic::Code::InvalidArgument);
    assert!(status.message().contains("JSON error"));
}

fn json_wire_sample_event_request() -> everruns_core::EventRequest {
    use everruns_core::{
        ContentPart, Controls, EventContext, EventRequest, ExternalActor, InputMessageData,
        RuntimeMessage, RuntimeMessageRole,
    };

    let message = RuntimeMessage {
        id: uuid::Uuid::now_v7().into(),
        role: RuntimeMessageRole::User,
        content: vec![ContentPart::text("Hello"), ContentPart::text("again")],
        phase: Some(everruns_contracts::ExecutionPhase::FinalAnswer),
        phase_source: Some(everruns_contracts::PhaseSource::Provider),
        controls: Some(Controls {
            locale: Some("uk-UA".to_string()),
            ..Default::default()
        }),
        metadata: Some([("count".to_string(), serde_json::json!(5314))].into()),
        external_actor: Some(ExternalActor {
            actor_id: "U0123456789".to_string(),
            actor_name: Some("Alice".to_string()),
            source: "slack".to_string(),
            metadata: None,
        }),
        created_at: chrono::Utc::now(),
    };

    let mut request = EventRequest::new(
        everruns_contracts::typed_id::SessionId::from_uuid(uuid::Uuid::now_v7()),
        EventContext::empty(),
        InputMessageData::new(message),
    );
    request.metadata = Some(serde_json::json!({"attempt": 2, "ratio": 0.5}));
    request
}

#[test]
fn test_event_request_json_bytes_and_struct_forms_agree() {
    let request = json_wire_sample_event_request();
    let expected = serde_json::to_value(&request).unwrap();

    for json_bytes in [false, true] {
        let payload = encode_event_payload(&request.data, request.metadata.as_ref(), json_bytes);
        assert_eq!(payload.data.is_some(), !json_bytes);
        assert_eq!(payload.data_json.is_empty(), !json_bytes);
        let mut proto_request = schema_event_request_to_proto(&request);
        proto_request.data = payload.data;
        proto_request.metadata = payload.metadata;
        proto_request.data_json = payload.data_json;
        proto_request.metadata_json = payload.metadata_json;

        let decoded = proto_event_request_to_schema(proto_request).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), expected);
    }
}

#[test]
fn test_event_json_bytes_and_struct_forms_agree() {
    let request = json_wire_sample_event_request();
    let event = everruns_core::Event {
        id: EventId::from_uuid(uuid::Uuid::now_v7()),
        event_type: request.event_type.clone(),
        ts: request.ts,
        session_id: request.session_id,
        context: request.context.clone(),
        data: request.data.clone(),
        metadata: request.metadata.clone(),
        tags: Some(vec!["t".to_string()]),
        sequence: Some(7),
    };
    let expected = serde_json::to_value(&event).unwrap();

    for json_bytes in [false, true] {
        let payload = encode_event_payload(&event.data, event.metadata.as_ref(), json_bytes);
        let mut proto_event = schema_event_to_proto(&event);
        proto_event.data = payload.data;
        proto_event.metadata = payload.metadata;
        proto_event.data_json = payload.data_json;
        proto_event.metadata_json = payload.metadata_json;

        let decoded = proto_event_to_schema(proto_event).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), expected);
    }
}

/// An event with neither wire form of `data` is still rejected.
#[test]
fn test_event_without_data_is_missing_field() {
    let mut proto_request = schema_event_request_to_proto(&json_wire_sample_event_request());
    proto_request.data = None;
    proto_request.data_json.clear();
    assert!(matches!(
        proto_event_request_to_schema(proto_request),
        Err(ConversionError::MissingField("data"))
    ));
}
