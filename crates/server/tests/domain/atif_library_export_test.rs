//! Synthetic pre-extraction wire fixture, exercised through the public export route.
use crate::test_harness::TestServer;
use axum::http::StatusCode;
use everruns_contracts::typed_id::PrincipalId;
use everruns_core::atif::{AtifOptions, build_trajectory};
use everruns_core::events::Event;
use everruns_server::storage::{CreateEventRow, CreatePrincipalRow, CreateSessionRow};
use serde_json::{Map, Value, json};

#[tokio::test]
async fn session_export_matches_library_and_pre_extraction_fixture() {
    let server = TestServer::in_memory().await;
    let principal = server
        .db
        .create_principal(CreatePrincipalRow {
            id: PrincipalId::new(),
            org_id: 1,
            kind: "organization".into(),
            subject_id: Some(uuid::Uuid::now_v7()),
            parent_principal_id: None,
            resolved_user_id: None,
            metadata: json!({"source": "synthetic_atif_parity"}),
        })
        .await
        .unwrap();
    let session = server
        .db
        .create_session(CreateSessionRow {
            org_id: 1,
            owner_principal_id: principal.id,
            ..Default::default()
        })
        .await
        .unwrap();
    let mut events: Vec<Event> =
        serde_json::from_str(include_str!("../../../core/src/atif/fixtures/events.json")).unwrap();
    for event in &mut events {
        event.session_id = session.id;
        server
            .db
            .create_event(CreateEventRow {
                session_id: session.id,
                event_type: event.event_type.clone(),
                ts: event.ts,
                context: serde_json::to_value(&event.context).unwrap(),
                data: serde_json::to_value(&event.data).unwrap(),
                metadata: None,
                tags: None,
            })
            .await
            .unwrap();
    }
    let response = server
        .get(&format!(
            "/v1/platform/sessions/{}/export?format=atif",
            session.id
        ))
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "application/json"
    );
    assert_eq!(
        response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("attachment; filename=\"{}.atif.json\"", session.id)
    );
    assert!(response.headers().get("x-atif-images-omitted").is_none());
    let mut actual = response.json_value();
    let library = build_trajectory(
        Some(&session.id.to_string()),
        &events,
        Map::new(),
        AtifOptions::default(),
    );
    assert_eq!(actual, library.document);
    actual["agent"]["version"] = json!("<version>");
    let mut expected: Value = serde_json::from_str(include_str!(
        "../../../core/src/atif/fixtures/server-export.json"
    ))
    .unwrap();
    expected["session_id"] = json!(session.id.to_string());
    assert_eq!(actual, expected);
    let body = response.text();
    assert!(!body.contains("sk-abcdef0123456789ABCDEF"));
    assert!(!body.contains("\"signature\""));
}

#[tokio::test]
async fn atif_exports_keep_foreign_sessions_out_of_scope() {
    use everruns_server::storage::CreateOrganizationRow;
    let server = TestServer::in_memory().await;
    let org = server
        .db
        .create_organization(CreateOrganizationRow {
            public_id: format!("org_{}", uuid::Uuid::now_v7().simple()),
            name: "Synthetic foreign org".into(),
            created_by: None,
        })
        .await
        .unwrap();
    let principal = server
        .db
        .create_principal(CreatePrincipalRow {
            id: PrincipalId::new(),
            org_id: org.org_id,
            kind: "organization".into(),
            subject_id: Some(uuid::Uuid::now_v7()),
            parent_principal_id: None,
            resolved_user_id: None,
            metadata: json!({}),
        })
        .await
        .unwrap();
    let session = server
        .db
        .create_session(CreateSessionRow {
            org_id: org.org_id,
            owner_principal_id: principal.id,
            ..Default::default()
        })
        .await
        .unwrap();
    for query in ["format=atif", "format=atif&segmented=true"] {
        server
            .get(&format!(
                "/v1/platform/sessions/{}/export?{query}",
                session.id
            ))
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
}
