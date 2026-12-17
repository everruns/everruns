//! A display-name edit through the REST API reaches the agent's Slack app
//! without reinstalling it.

use crate::channels::slack::provisioning::test_support::{provisioner, stored};
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn branding_rest_edit_reaches_slack_without_reinstalling() {
    use crate::{
        auth,
        domains::{
            agents::{CreateAgent, types::CreateAgentRequest},
            common::{Command, Ctx},
        },
        services::CapabilityService,
        storage::CreateAgentChannelRow,
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use everruns_core::{Caller, DEFAULT_ORG_ID, DeploymentGrade};
    use std::sync::Arc;
    use tower::ServiceExt;
    let server = MockServer::start().await;
    let (provisioner, db) = provisioner(&server);
    db.upsert_org_slack_connection(stored(DEFAULT_ORG_ID, "T1", chrono::Duration::hours(1)))
        .await
        .unwrap();
    crate::setup::org_init::initialize_org_harnesses(&db, DEFAULT_ORG_ID)
        .await
        .unwrap();
    let ctx = Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID), db.clone(), None);
    let agent = CreateAgent(
        serde_json::from_value::<CreateAgentRequest>(
            json!({"name":"rest-branding", "system_prompt":"Be helpful"}),
        )
        .unwrap(),
    )
    .run(&ctx)
    .await
    .unwrap();
    db.create_agent_channel(DEFAULT_ORG_ID, CreateAgentChannelRow {
        agent_id: agent.internal_id, public_id: format!("appchan_{}", uuid::Uuid::now_v7().simple()), channel_type: "slack".into(),
        channel_config: json!({"provisioned_app":{"app_id":"A1","client_id":"c1","client_secret":"s1","team_id":"T1"}}),
        channel_config_encrypted: None, auth: None, auth_encrypted: None, enabled: true, status: "live".into(), actor_id: None, owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1).uuid(), resolved_owner_user_id: None,
    }).await.unwrap();
    let manifest = json!({"display_information":{"name":"Old"}, "features":{"bot_user":{"display_name":"Old"}}, "oauth_config":{"scopes":{"bot":["chat:write"]}}});
    Mock::given(path("/apps.manifest.export"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok":true,"manifest":manifest})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/apps.manifest.update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true})))
        .expect(1)
        .mount(&server)
        .await;
    let auth = auth::AuthState::builtin(auth::AuthConfig::default(), db.clone());
    let state = super::AppState::new(
        db.clone(),
        None,
        Arc::new(CapabilityService::new(db, None)),
        auth,
        DeploymentGrade::Dev,
        Arc::new(crate::platform::oss_host_composition()),
        Arc::new(crate::platform::oss_built_in_harnesses()),
    )
    .with_slack_provisioner(Some(Arc::new(provisioner)));
    let response = super::routes(state).oneshot(Request::builder().method("PATCH").uri(format!("/v1/platform/agents/{}",agent.public_id))
        .header("content-type","application/json").body(Body::from(json!({"display_name":"Renamed in Everruns","description":"Edited in Everruns"}).to_string())).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let requests = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let requests = server.received_requests().await.unwrap();
            if requests.len() == 2 {
                break requests;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("REST edit reaches Slack");
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    let updated: Value = serde_json::from_str(body["manifest"].as_str().unwrap()).unwrap();
    assert_eq!(
        updated["display_information"]["name"],
        "Renamed in Everruns"
    );
    assert_eq!(
        updated["display_information"]["description"],
        "Edited in Everruns"
    );
    assert_eq!(
        updated["features"]["bot_user"]["display_name"],
        "Renamed in Everruns"
    );
    assert_eq!(updated["oauth_config"], manifest["oauth_config"]);
}
