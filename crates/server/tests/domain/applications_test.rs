//! Publication, resource ownership and consumer authority are one boundary.
use crate::{agent_api_channel_test::call, test_harness::TestServer};
use axum::http::{Method, StatusCode};
use everruns_contracts::typed_id::ApplicationId;
use everruns_core::DEFAULT_ORG_ID;
use everruns_server::domains::applications::ApplicationInput;
use serde_json::{Value, json};

async fn collaboration_fixture(server: &TestServer) -> Value {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("error")
        .with_test_writer()
        .try_init();
    let mut body = input(json!([]));
    body["config"]["collaboration"] =
        json!({"external_agents":true,"allow_room_creation":true,"allow_participant_invites":true});
    publish_fixture(server, body).await
}
async fn agent_grant(server: &TestServer, app: &Value, handle: &str, write: bool) -> Value {
    server.post(&format!("/v1/platform/applications/{}/agent-grants",app["id"].as_str().unwrap()),json!({"name":handle,"handle":handle,"can_post":write,"can_create":true,"can_invite":true})).await.assert_success().json()
}
async fn agent_access(server: &TestServer, app: &Value, grant: &Value) -> String {
    let v: Value = call(
        server,
        Method::POST,
        &format!(
            "/v1/applications/{}/agent-token",
            app["id"].as_str().unwrap()
        ),
        Some(grant["secret"].as_str().unwrap()),
        None,
    )
    .await
    .assert_success()
    .json();
    assert_eq!(v["expires_in"], 900);
    v["access_token"].as_str().unwrap().into()
}
async fn operation(server: &TestServer, app: &Value, token: &str, op: &str, args: Value) -> Value {
    call(
        server,
        Method::POST,
        &format!(
            "/v1/applications/{}/collaboration",
            app["id"].as_str().unwrap()
        ),
        Some(token),
        Some(json!({"operation":op,"arguments":args})),
    )
    .await
    .assert_success()
    .json()
}
async fn collaboration_status(
    server: &TestServer,
    app: &Value,
    token: &str,
    op: &str,
    args: Value,
    status: StatusCode,
) {
    call(
        server,
        Method::POST,
        &format!(
            "/v1/applications/{}/collaboration",
            app["id"].as_str().unwrap()
        ),
        Some(token),
        Some(json!({"operation":op,"arguments":args})),
    )
    .await
    .assert_status(status);
}

#[tokio::test]
async fn agent_installation_is_scoped_revocable_and_not_a_management_credential() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let other = collaboration_fixture(&server).await;
    let grant = agent_grant(&server, &app, "planner", true).await;
    let access = agent_access(&server, &app, &grant).await;
    server
        .post(
            &format!(
                "/v1/platform/applications/{}/agent-grants",
                app["id"].as_str().unwrap()
            ),
            json!({"name":"Duplicate","handle":"planner"}),
        )
        .await
        .assert_status(StatusCode::CONFLICT);
    let bindings:i64=sqlx::query_scalar("SELECT count(*) FROM virtual_user_bindings WHERE provider='application_agent' AND realm=$1").bind(app["id"].as_str().unwrap()).fetch_one(&server.pool).await.unwrap();
    assert_eq!(
        bindings, 1,
        "failed enrollment rolls back its identity binding too"
    );
    let profile = operation(&server, &app, &access, "whoami", json!({})).await;
    assert_eq!(profile["handle"], "planner");
    assert_eq!(profile["kind"], "agent");
    let stored: String =
        sqlx::query_scalar("SELECT secret_hash FROM application_agent_grants WHERE id=$1")
            .bind(
                grant["grant_id"]
                    .as_str()
                    .unwrap()
                    .parse::<uuid::Uuid>()
                    .unwrap(),
            )
            .fetch_one(server.db.database().pool())
            .await
            .unwrap();
    assert_ne!(stored, grant["secret"].as_str().unwrap());
    assert_eq!(stored.len(), 64);
    collaboration_status(
        &server,
        &other,
        &access,
        "whoami",
        json!({}),
        StatusCode::FORBIDDEN,
    )
    .await;
    let jwt = everruns_server::auth::jwt::JwtService::new(
        everruns_server::auth::AuthConfig::default().jwt,
    );
    assert!(jwt.validate_access_token(&access).is_err());
    assert!(jwt.validate_runtime_token(&access).is_err());
    // AuthMode::None deliberately exposes the development platform without
    // credentials. Exercise this boundary with authentication enabled.
    let authenticated = TestServer::in_memory_authenticated().await;
    call(&authenticated,Method::POST,"/mcp",Some(&access),Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute","arguments":{"commands":"list_agents"}}}))).await.assert_status(StatusCode::UNAUTHORIZED);
    call(
        &authenticated,
        Method::GET,
        "/v1/platform/applications",
        Some(&access),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    server
        .delete(&format!(
            "/v1/platform/applications/{}/agent-grants/{}",
            app["id"].as_str().unwrap(),
            grant["grant_id"].as_str().unwrap()
        ))
        .await
        .assert_success();
    collaboration_status(
        &server,
        &app,
        &access,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    call(
        &server,
        Method::POST,
        &format!(
            "/v1/applications/{}/agent-token",
            app["id"].as_str().unwrap()
        ),
        Some(grant["secret"].as_str().unwrap()),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn runtime_room_creation_is_atomic_bounded_and_keeps_application_credentials_valid() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let grant = agent_grant(&server, &app, "creator", true).await;
    let access = agent_access(&server, &app, &grant).await;
    let browser = token(&server, &app, "reader").await;
    let input = json!({"name":"Review","slug":"review","idempotency_key":"request-1"});
    let first = operation(&server, &app, &access, "room_create", input.clone()).await;
    let second = operation(&server, &app, &access, "room_create", input.clone()).await;
    assert_eq!(first, second);
    let mut changed = input.clone();
    changed["name"] = json!("Different");
    collaboration_status(
        &server,
        &app,
        &access,
        "room_create",
        changed,
        StatusCode::CONFLICT,
    )
    .await;
    let current: Value = server
        .get(&format!(
            "/v1/platform/applications/{}",
            app["id"].as_str().unwrap()
        ))
        .await
        .assert_success()
        .json();
    assert_eq!(current["version"], app["version"]);
    assert!(current["resources"].as_array().unwrap().is_empty());
    call(
        &server,
        Method::GET,
        &format!("/v1/applications/{}/manifest", app["id"].as_str().unwrap()),
        Some(&browser),
        None,
    )
    .await
    .assert_success();
    let hidden = operation(&server, &app, &browser, "room_list", json!({})).await;
    assert!(hidden["data"].as_array().unwrap().is_empty());
    collaboration_status(
        &server,
        &app,
        &browser,
        "room_read",
        json!({"slug":"review"}),
        StatusCode::NOT_FOUND,
    )
    .await;
    let mut unavailable = json!({"name":"Bad","slug":"bad-room","idempotency_key":"request-2","agents":["agent_nonexistent"]});
    collaboration_status(
        &server,
        &app,
        &access,
        "room_create",
        unavailable.clone(),
        StatusCode::BAD_REQUEST,
    )
    .await;
    unavailable["agents"] = json!([]);
    unavailable["visibility"] = json!("application");
    collaboration_status(
        &server,
        &app,
        &access,
        "room_create",
        unavailable,
        StatusCode::BAD_REQUEST,
    )
    .await;
    let rooms = operation(&server, &app, &access, "room_list", json!({})).await;
    assert_eq!(rooms["data"].as_array().unwrap().len(), 1);
    let participant = grant["participant"]["id"].as_str().unwrap();
    server
        .patch(
            &format!(
                "/v1/platform/applications/{}/participants/{participant}",
                app["id"].as_str().unwrap()
            ),
            json!({"active":true,"can_create":false,"can_invite":false}),
        )
        .await
        .assert_success();
    collaboration_status(
        &server,
        &app,
        &access,
        "room_create",
        json!({"name":"Denied","slug":"denied","idempotency_key":"request-3"}),
        StatusCode::FORBIDDEN,
    )
    .await;
}

#[tokio::test]
async fn agents_collaborate_with_durable_deliveries_and_revision_checked_files() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let alice = agent_grant(&server, &app, "alice", true).await;
    let bob = agent_grant(&server, &app, "bob", true).await;
    let a = agent_access(&server, &app, &alice).await;
    let b = agent_access(&server, &app, &bob).await;
    let room=operation(&server,&app,&a,"room_create",json!({"name":"Launch","slug":"launch","idempotency_key":"launch","participants":[bob["participant"]["id"]]})).await;
    let post =
        json!({"slug":"launch","text":"@bob please review the plan","idempotency_key":"post-1"});
    let message = operation(&server, &app, &a, "room_post", post.clone()).await;
    assert_eq!(message["author"]["kind"], "outside_agent");
    assert_eq!(message["hops"], 1);
    assert_eq!(
        operation(&server, &app, &a, "room_post", post).await["id"],
        message["id"]
    );
    let pending = operation(&server, &app, &b, "get_deliveries", json!({})).await;
    assert_eq!(pending["data"].as_array().unwrap().len(), 1);
    assert_eq!(
        operation(&server, &app, &b, "get_deliveries", json!({})).await,
        pending
    );
    let delivery = pending["data"][0]["id"].clone();
    collaboration_status(
        &server,
        &app,
        &a,
        "ack_delivery",
        json!({"delivery_id":delivery}),
        StatusCode::NOT_FOUND,
    )
    .await;
    operation(
        &server,
        &app,
        &b,
        "ack_delivery",
        json!({"delivery_id":delivery}),
    )
    .await;
    operation(
        &server,
        &app,
        &b,
        "ack_delivery",
        json!({"delivery_id":delivery}),
    )
    .await;
    assert!(
        operation(&server, &app, &b, "get_deliveries", json!({})).await["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    operation(&server,&app,&b,"room_post",json!({"slug":"launch","text":"@alice reviewed","reply_to":message["id"],"idempotency_key":"reply-1"})).await;
    assert_eq!(
        operation(&server, &app, &a, "get_deliveries", json!({})).await["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    operation(
        &server,
        &app,
        &a,
        "room_write_file",
        json!({"slug":"launch","path":"/plan.md","content":"Draft plan","if_version":0}),
    )
    .await;
    let edited=operation(&server,&app,&b,"room_edit_file",json!({"slug":"launch","path":"/plan.md","edits":[{"old_text":"Draft","new_text":"Reviewed"}]})).await;
    assert_eq!(edited["version"], 2);
    collaboration_status(
        &server,
        &app,
        &a,
        "room_write_file",
        json!({"slug":"launch","path":"/plan.md","content":"Overwrite","if_version":1}),
        StatusCode::CONFLICT,
    )
    .await;
    let file = operation(
        &server,
        &app,
        &a,
        "room_read_file",
        json!({"slug":"launch","path":"/plan.md"}),
    )
    .await;
    assert_eq!(file["content"], "Reviewed plan");
    let messages = operation(&server, &app, &b, "room_read", json!({"slug":"launch"})).await;
    assert_eq!(messages["data"].as_array().unwrap().len(), 1);
    let history = operation(
        &server,
        &app,
        &b,
        "room_file_history",
        json!({"slug":"launch","path":"/plan.md"}),
    )
    .await;
    assert_eq!(history["data"].as_array().unwrap().len(), 2);
    let updates = operation(&server, &app, &b, "get_updates", json!({})).await;
    assert!(updates["data"].as_array().unwrap().len() >= 4);
    assert!(!updates.to_string().contains("session_id"));
    operation(&server, &app, &b, "room_leave", json!({"slug":"launch"})).await;
    collaboration_status(
        &server,
        &app,
        &b,
        "room_read_file",
        json!({"slug":"launch","path":"/plan.md","version":1}),
        StatusCode::NOT_FOUND,
    )
    .await;
    assert!(
        operation(&server, &app, &b, "get_updates", json!({})).await["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        operation(&server, &app, &b, "get_deliveries", json!({})).await["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(room["room_id"].as_str().unwrap().starts_with("room_"));
    operation(
        &server,
        &app,
        &a,
        "room_invite",
        json!({"slug":"launch","participant_id":bob["participant"]["id"]}),
    )
    .await;
    let renewed = operation(
        &server,
        &app,
        &b,
        "room_read_file",
        json!({"slug":"launch","path":"/plan.md","version":1}),
    )
    .await;
    assert_eq!(renewed["content"], "Draft plan");
    assert_eq!(
        pending["data"][0]["message"]["id"], message["id"],
        "deliveries use the same reply IDs as room messages"
    );
}

#[tokio::test]
async fn application_mcp_and_http_enforce_the_same_read_only_participant() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let creator = agent_grant(&server, &app, "owner", true).await;
    let observer = agent_grant(&server, &app, "observer", false).await;
    let owner = agent_access(&server, &app, &creator).await;
    let read = agent_access(&server, &app, &observer).await;
    operation(&server,&app,&owner,"room_create",json!({"name":"Review","slug":"review","idempotency_key":"room","participants":[observer["participant"]["id"]]})).await;
    let path = format!("/v1/applications/{}/mcp", app["id"].as_str().unwrap());
    let list: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&read),
        Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})),
    )
    .await
    .assert_success()
    .json();
    assert!(
        !list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "room_post")
    );
    let posted:Value=call(&server,Method::POST,&path,Some(&read),Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"room_post","arguments":{"slug":"review","text":"Denied","idempotency_key":"post"}}}))).await.assert_success().json();
    assert_eq!(posted["result"]["isError"], true);
    call(
        &server,
        Method::POST,
        &format!(
            "/v1/applications/{}/rooms/review/messages",
            app["id"].as_str().unwrap()
        ),
        Some(&read),
        Some(json!({"text":"Denied","idempotency_key":"post"})),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    collaboration_status(
        &server,
        &app,
        &read,
        "room_write_file",
        json!({"slug":"review","path":"/no.md","content":"Denied","if_version":0}),
        StatusCode::FORBIDDEN,
    )
    .await;
    let view:Value=call(&server,Method::POST,&path,Some(&read),Some(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"room_read","arguments":{"slug":"review"}}}))).await.assert_success().json();
    assert_eq!(view["result"]["isError"], false);
}

#[tokio::test]
async fn application_room_dispatch_recovers_hosted_wakes_and_outgoing_posts() {
    use everruns_contracts::{
        runtime::events::ConversationMessageData,
        typed_id::{MessageId, SessionId, TurnId},
    };
    use everruns_core::{EventContext, EventRequest};
    use everruns_server::domains::{
        messages::MessageService, rooms::dispatch, sessions::SessionService,
    };
    let server = TestServer::in_memory().await;
    let native: Value = server
        .post(
            "/v1/platform/agents",
            json!({"name":"triage","system_prompt":"Review requests"}),
        )
        .await
        .assert_success()
        .json();
    let mut body = input(json!([]));
    body["config"]["collaboration"] = json!({"external_agents":true,"allow_room_creation":true,"templates":[{"name":"conversation","agents":[native["id"]]}]});
    let app = publish_fixture(&server, body).await;
    let grant = agent_grant(&server, &app, "planner", true).await;
    let access = agent_access(&server, &app, &grant).await;
    let room = operation(
        &server,
        &app,
        &access,
        "room_create",
        json!({"name":"Triage","slug":"triage","idempotency_key":"room","agents":[native["id"]]}),
    )
    .await;
    let roster:Value=call(&server,Method::POST,&format!("/v1/applications/{}/mcp",app["id"].as_str().unwrap()),Some(&access),Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"room_get","arguments":{"slug":"triage"}}}))).await.assert_success().json();
    let hosted = roster["result"]["structuredContent"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "agent")
        .expect("MCP discovery exposes the hosted member's mention handle");
    assert!(hosted.get("instructions").is_none());
    assert!(hosted.get("session_id").is_none());
    let request = format!("@{} review the request", hosted["handle"].as_str().unwrap());
    operation(
        &server,
        &app,
        &access,
        "room_post",
        json!({"slug":"triage","text":request,"idempotency_key":"post"}),
    )
    .await;
    let sessions = SessionService::new(server.db.clone());
    let messages = MessageService::new(
        server.db.clone(),
        server.runner.clone(),
        everruns_server::live_updates::event_delivery::EventDelivery::in_memory(),
    );
    assert!(
        dispatch::tick(&server.db, &sessions, &messages)
            .await
            .unwrap()
    );
    let room_id: everruns_contracts::typed_id::RoomId =
        room["room_id"].as_str().unwrap().parse().unwrap();
    let session: uuid::Uuid =
        sqlx::query_scalar("SELECT session_id FROM room_agent_sessions WHERE room_id=$1")
            .bind(room_id.uuid())
            .fetch_one(&server.pool)
            .await
            .unwrap();
    // Simulate a crash after admission and before acknowledging the durable wake.
    sqlx::query(
        "UPDATE application_room_wakes SET delivered_at=NULL,next_attempt=now(),lease_until=NULL",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    assert!(
        dispatch::tick(&server.db, &sessions, &messages)
            .await
            .unwrap()
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM events WHERE session_id=$1 AND event_type='input.message'",
    )
    .bind(session)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(
        count, 1,
        "recovered delivery must not admit the same input twice"
    );
    let event = server
        .event_service
        .emit(EventRequest::new(
            SessionId::from_uuid(session),
            EventContext::turn(TurnId::new(), MessageId::new()),
            ConversationMessageData {
                message_id: MessageId::new(),
                text: "@planner reviewed the request".into(),
                tool_call_id: "send-1".into(),
                files: vec![],
                delivery: None,
            },
        ))
        .await
        .unwrap();
    let captured: i64 =
        sqlx::query_scalar("SELECT count(*) FROM application_room_outbound WHERE session_id=$1")
            .bind(session)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        captured, 1,
        "V1 persists outgoing work with its event before listener acknowledgement"
    );
    dispatch::queue_event(&server.db, &event).await.unwrap();
    dispatch::queue_event(&server.db, &event).await.unwrap();
    assert!(
        dispatch::tick(&server.db, &sessions, &messages)
            .await
            .unwrap()
    );
    let delivered = operation(&server, &app, &access, "get_deliveries", json!({})).await;
    assert_eq!(delivered["data"].as_array().unwrap().len(), 1);
    assert_eq!(
        delivered["data"][0]["message"]["text"],
        "@planner reviewed the request"
    );
}

#[tokio::test]
async fn api_only_applications_can_publish_before_creating_the_first_room() {
    let server = TestServer::in_memory().await;
    let mut body = input(json!([]));
    body["config"]["api_only"] = json!(true);
    body["config"]["collaboration"] = json!({"external_agents":true,"allow_room_creation":true});
    let app: Value = server
        .post("/v1/platform/applications", body)
        .await
        .assert_success()
        .json();
    let app: Value = server
        .post(
            &format!(
                "/v1/platform/applications/{}/status",
                app["id"].as_str().unwrap()
            ),
            json!({"version":1,"status":"published"}),
        )
        .await
        .assert_success()
        .json();
    assert!(app["public_url"].is_null());
    let grant = agent_grant(&server, &app, "builder", true).await;
    let access = agent_access(&server, &app, &grant).await;
    operation(
        &server,
        &app,
        &access,
        "room_create",
        json!({"name":"First","slug":"first","idempotency_key":"first"}),
    )
    .await;
}

async fn chat(server: &TestServer) -> String {
    let agent:Value=server.post("/v1/platform/agents",json!({"name":format!("app-agent-{}",uuid::Uuid::new_v4().simple()),"system_prompt":"Help"})).await.assert_success().json();
    let agent = agent["id"].as_str().unwrap();
    let channel: Value = server
        .post(
            &format!("/v1/platform/agents/{agent}/channels"),
            json!({"channel_type":"work_chat","channel_config":{}}),
        )
        .await
        .assert_success()
        .json();
    let channel = channel["id"].as_str().unwrap().to_string();
    server
        .post(
            &format!("/v1/platform/agents/{agent}/channels/{channel}/publish"),
            json!({}),
        )
        .await
        .assert_success();
    channel
}
fn input(resources: Value) -> Value {
    json!({"name":"Content studio","slug":format!("studio-{}",uuid::Uuid::new_v4().simple()),"description":"A shared workspace","config":{"membership":"open","show_in_sidebar":true},"resources":resources})
}
async fn publish_fixture(server: &TestServer, input: Value) -> Value {
    let app: Value = server
        .post("/v1/platform/applications", input)
        .await
        .assert_success()
        .json();
    let app = server
        .db
        .set_application_status(
            DEFAULT_ORG_ID,
            app["id"].as_str().unwrap().parse().unwrap(),
            1,
            "published",
        )
        .await
        .unwrap();
    serde_json::to_value(app).unwrap()
}
async fn token(server: &TestServer, app: &Value, subject: &str) -> String {
    let id: ApplicationId = app["id"].as_str().unwrap().parse().unwrap();
    let user = server
        .db
        .resolve_runtime_identity(
            everruns_server::storage::runtime_identity::VerifiedRuntimeIdentity {
                org_id: DEFAULT_ORG_ID,
                provider: "oidc".into(),
                realm: format!("application:{id}"),
                subject: subject.into(),
                name: subject.into(),
                avatar_url: None,
                management_user_id: None,
            },
        )
        .await
        .unwrap();
    let binding = server
        .db
        .list_virtual_user_bindings(DEFAULT_ORG_ID, user.id)
        .await
        .unwrap();
    everruns_server::auth::jwt::JwtService::new(everruns_server::auth::AuthConfig::default().jwt)
        .generate_application_token(
            DEFAULT_ORG_ID,
            user.id,
            binding[0].id,
            everruns_server::auth::jwt::ApplicationIdentityClaims {
                id,
                version: app["version"].as_i64().unwrap(),
                subject: subject.into(),
                email: Some(format!("{subject}@example.com")),
            },
        )
        .unwrap()
}
#[tokio::test]
async fn application_stable_names_versions_and_resource_ownership() {
    let server = TestServer::in_memory().await;
    let first = chat(&server).await;
    let mut body =
        input(json!([{"kind":"chat","slug":"assistant","name":"Assistant","resource_id":first}]));
    let app: Value = server
        .post("/v1/platform/applications", body.clone())
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    let path = format!("/v1/platform/applications/{}", app["id"].as_str().unwrap());
    assert_eq!(
        app["resources"][0]["resource_id"], first,
        "public and internal IDs differ"
    );
    server
        .post("/v1/platform/applications", body.clone())
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut duplicate = body.clone();
    duplicate["slug"] = json!(format!("other-{}", uuid::Uuid::new_v4().simple()));
    server
        .post("/v1/platform/applications", duplicate)
        .await
        .assert_status(StatusCode::CONFLICT);
    body["version"] = json!(0);
    server
        .patch(&path, body.clone())
        .await
        .assert_status(StatusCode::CONFLICT);
    body["version"] = json!(1);
    body["slug"] = json!("changed-name");
    server
        .patch(&path, body.clone())
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    body["slug"] = app["slug"].clone();
    body["resources"] = json!([]);
    server.patch(&path, body.clone()).await.assert_success();
    server
        .post(
            &format!("{path}/status"),
            json!({"version":2,"status":"archived"}),
        )
        .await
        .assert_success();
    body.as_object_mut().unwrap().remove("version");
    server
        .post("/v1/platform/applications", body)
        .await
        .assert_status(StatusCode::CONFLICT);
    let hidden: Value = server
        .get("/v1/platform/applications")
        .await
        .assert_success()
        .json();
    assert!(
        !hidden
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == app["id"])
    );
    let archived: Value = server
        .get("/v1/platform/applications?include_archived=true")
        .await
        .assert_success()
        .json();
    assert!(
        archived
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == app["id"])
    );
    let restored: Value = server
        .post(
            &format!("{path}/status"),
            json!({"version":3,"status":"draft"}),
        )
        .await
        .assert_success()
        .json();
    assert_eq!(restored["status"], "draft");
    assert_eq!(restored["slug"], app["slug"]);
    assert_eq!(restored["version"], 4);
}
#[tokio::test]
async fn application_credential_spans_its_chats_but_not_other_users_or_applications() {
    let server = TestServer::in_memory().await;
    let a = chat(&server).await;
    let b = chat(&server).await;
    let foreign = chat(&server).await;
    let app = publish_fixture(
        &server,
        input(json!([
            {"kind":"chat","slug":"writer","name":"Writer","resource_id":a},
            {"kind":"chat","slug":"reviewer","name":"Reviewer","resource_id":b}
        ])),
    )
    .await;
    let alice = token(&server, &app, "alice").await;
    let bob = token(&server, &app, "bob").await;
    let jwt = everruns_server::auth::jwt::JwtService::new(
        everruns_server::auth::AuthConfig::default().jwt,
    );
    let claims = jwt.validate_runtime_token(&alice).unwrap();
    let standalone = jwt
        .generate_runtime_token(
            DEFAULT_ORG_ID,
            claims.sub.parse().unwrap(),
            a.clone(),
            claims.binding_id,
        )
        .unwrap();
    call(
        &server,
        Method::GET,
        &format!("/v1/channels/{a}/sessions"),
        Some(&standalone),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    call(
        &server,
        Method::POST,
        &format!("/v1/channels/{a}/runtime-auth"),
        Some(&standalone),
        Some(json!({})),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    for channel in [&a, &b] {
        let base = format!("/v1/channels/{channel}/sessions");
        let session: Value = call(
            &server,
            Method::POST,
            &base,
            Some(&alice),
            Some(json!({"title":"Private"})),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();
        call(
            &server,
            Method::GET,
            &format!("{base}/{}", session["id"].as_str().unwrap()),
            Some(&bob),
            None,
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
    }
    call(
        &server,
        Method::GET,
        &format!("/v1/channels/{foreign}/sessions"),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    let other = publish_fixture(
        &server,
        input(json!([{ "kind":"chat","slug":"other-chat","name":"Other","resource_id":foreign }])),
    )
    .await;
    call(
        &server,
        Method::GET,
        &format!(
            "/v1/applications/{}/manifest",
            other["id"].as_str().unwrap()
        ),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    let path = format!("/v1/applications/{}/manifest", app["id"].as_str().unwrap());
    call(&server, Method::GET, &path, Some(&alice), None)
        .await
        .assert_success();
    server
        .post(
            &format!(
                "/v1/platform/applications/{}/status",
                app["id"].as_str().unwrap()
            ),
            json!({"version":2,"status":"draft"}),
        )
        .await
        .assert_success();
    call(&server, Method::GET, &path, Some(&alice), None)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    call(
        &server,
        Method::GET,
        &format!("/v1/channels/{a}/sessions"),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
}
#[tokio::test]
async fn application_rooms_and_memory_enforce_resource_access_and_attribution() {
    let server = TestServer::in_memory().await;
    let room: Value = server
        .post(
            "/v1/platform/rooms",
            json!({"name":"Editorial room","topic":"Work together"}),
        )
        .await
        .assert_success()
        .json();
    let memory: Value = server
        .post(
            "/v1/platform/memories",
            json!({"name":"application-handbook"}),
        )
        .await
        .assert_success()
        .json();
    let mut body = input(json!([
        {"kind":"room","slug":"editorial","name":"Editorial","resource_id":room["id"]},
        {"kind":"memory","slug":"handbook","name":"Handbook","resource_id":memory["id"],"writable":false}
    ]));
    let mut app = publish_fixture(&server, body.clone()).await;
    assert_eq!(app["resources"][1]["resource_id"], memory["id"]);
    let alice = token(&server, &app, "alice").await;
    let base = format!("/v1/applications/{}", app["id"].as_str().unwrap());
    let message: Value = call(
        &server,
        Method::POST,
        &format!("{base}/rooms/editorial/messages"),
        Some(&alice),
        Some(json!({"text":"Hello"})),
    )
    .await
    .assert_success()
    .json();
    assert_eq!(message["author"]["display_name"], "alice");
    assert!(message.get("session_id").is_none());
    call(
        &server,
        Method::POST,
        &format!("{base}/rooms/editorial/messages"),
        Some(&alice),
        Some(json!({"text":"Spoof","as_member":"someone-else"})),
    )
    .await
    .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    call(
        &server,
        Method::PUT,
        &format!("{base}/memory/handbook"),
        Some(&alice),
        Some(json!({"path":"/notes.md","content":"private","create":true})),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    body["resources"][1]["writable"] = json!(true);
    body["version"] = json!(2);
    app = server
        .patch(
            &format!("/v1/platform/applications/{}", app["id"].as_str().unwrap()),
            body.clone(),
        )
        .await
        .assert_success()
        .json();
    call(
        &server,
        Method::GET,
        &format!("{base}/manifest"),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    let alice = token(&server, &app, "alice").await;
    call(
        &server,
        Method::PUT,
        &format!("{base}/memory/handbook"),
        Some(&alice),
        Some(json!({"path":"/notes.md","content":"shared","create":true})),
    )
    .await
    .assert_success();
    let read: Value = call(
        &server,
        Method::GET,
        &format!("{base}/memory/handbook?path=/notes.md&file=true"),
        Some(&alice),
        None,
    )
    .await
    .assert_success()
    .json();
    assert_eq!(read["content"], "shared");
    call(
        &server,
        Method::PUT,
        &format!("{base}/memory/handbook"),
        Some(&alice),
        Some(json!({"path":"/../escape","content":"x","create":true})),
    )
    .await
    .assert_status(StatusCode::BAD_REQUEST);
    body["config"]["membership"] = json!("invites");
    body["config"]["invites"] = json!(["bob@example.com"]);
    body["version"] = json!(3);
    app = server
        .patch(
            &format!("/v1/platform/applications/{}", app["id"].as_str().unwrap()),
            body,
        )
        .await
        .assert_success()
        .json();
    let revoked = token(&server, &app, "alice").await;
    call(
        &server,
        Method::GET,
        &format!("{base}/manifest"),
        Some(&revoked),
        None,
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    let bob = token(&server, &app, "bob").await;
    call(
        &server,
        Method::GET,
        &format!("{base}/manifest"),
        Some(&bob),
        None,
    )
    .await
    .assert_success();
    let info: Value = call(
        &server,
        Method::GET,
        &format!("{base}/rooms/editorial"),
        Some(&bob),
        None,
    )
    .await
    .assert_success()
    .json();
    let member = info["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["display_name"] == "bob")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    server
        .delete(&format!(
            "/v1/platform/rooms/{}/members/{member}",
            room["id"].as_str().unwrap()
        ))
        .await
        .assert_success();
    call(
        &server,
        Method::GET,
        &format!("{base}/rooms/editorial"),
        Some(&bob),
        None,
    )
    .await
    .assert_status(StatusCode::NOT_FOUND);
}
#[test]
fn application_configuration_rejects_unsafe_names_and_unimplemented_automation() {
    for value in [
        json!({"name":"Studio","slug":"content-studio"}),
        json!({"name":"Studio","slug":"content-studio","config":{}}),
    ] {
        let request: ApplicationInput = serde_json::from_value(value).unwrap();
        assert_eq!(
            request.config.membership,
            everruns_server::domains::agent_channels::record::work_chat::WorkChatMembership::OrgUsers
        );
    }
    assert_eq!(
        everruns_server::domains::applications::ApplicationConfig::default().membership,
        everruns_server::domains::agent_channels::record::work_chat::WorkChatMembership::OrgUsers
    );
    for slug in ["-bad", "example.com", "ab", "ab--"] {
        let mut value = input(json!([]));
        value["slug"] = json!(slug);
        let mut request: ApplicationInput = serde_json::from_value(value).unwrap();
        assert!(request.prepare().is_err(), "{slug}");
    }
    for slug in ["login", "api", "abcdefghij"] {
        let mut value = input(json!([]));
        value["slug"] = json!(slug);
        let mut request: ApplicationInput = serde_json::from_value(value).unwrap();
        assert!(
            request.prepare().is_ok(),
            "org-scoped slug {slug} is not a hostname"
        );
    }
    let mut value = input(json!([]));
    value["config"]["automations"] = json!(true);
    let mut request: ApplicationInput = serde_json::from_value(value).unwrap();
    assert!(request.prepare().is_err());
}

#[tokio::test]
async fn application_oidc_exchange_isolated_identity_verified_email_and_no_self_renewal() {
    use jsonwebtoken::{Algorithm, EncodingKey, Header};
    let server = TestServer::in_memory().await;
    let issuer = "https://application-identity.example.com";
    server
        .application_verifier
        .prime_oidc(
            issuer,
            &format!("{issuer}/jwks"),
            serde_json::from_str(include_str!("fixtures/application-oidc-test-jwks.json")).unwrap(),
        )
        .await;
    // Publicly committed fixture key; never a deployment credential.
    let key = EncodingKey::from_rsa_pem(include_bytes!("fixtures/application-oidc-test-key.pem"))
        .unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("application-test".into());
    let now = chrono::Utc::now().timestamp();
    let mut claims = json!({"iss":issuer,"sub":"alice","aud":"application-tests","iat":now,"exp":now+900,"email":"alice@example.com","email_verified":true});
    let identity = jsonwebtoken::encode(&header, &claims, &key).unwrap();
    let room: Value = server
        .post("/v1/platform/rooms", json!({"name":"Identity room"}))
        .await
        .assert_success()
        .json();
    let mut body =
        input(json!([{"kind":"room","slug":"general","name":"General","resource_id":room["id"]}]));
    body["config"]["membership"] = json!("invites");
    body["config"]["invites"] = json!(["alice@example.com"]);
    let app = publish_fixture(&server, body).await;
    let path = format!(
        "/v1/applications/{}/runtime-auth",
        app["id"].as_str().unwrap()
    );
    let first: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&identity),
        Some(json!({})),
    )
    .await
    .assert_success()
    .json();
    let again: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&identity),
        Some(json!({})),
    )
    .await
    .assert_success()
    .json();
    assert_eq!(first["virtual_user_id"], again["virtual_user_id"]);
    call(
        &server,
        Method::POST,
        &path,
        first["access_token"].as_str(),
        Some(json!({})),
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    claims["email_verified"] = json!(false);
    let unverified = jsonwebtoken::encode(&header, &claims, &key).unwrap();
    call(
        &server,
        Method::POST,
        &path,
        Some(&unverified),
        Some(json!({})),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    claims["email_verified"] = json!(true);
    claims["aud"] = json!("other-client");
    let wrong = jsonwebtoken::encode(&header, &claims, &key).unwrap();
    call(&server, Method::POST, &path, Some(&wrong), Some(json!({})))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let room: Value = server
        .post("/v1/platform/rooms", json!({"name":"Second identity room"}))
        .await
        .assert_success()
        .json();
    let other = publish_fixture(
        &server,
        input(json!([{"kind":"room","slug":"general","name":"General","resource_id":room["id"]}])),
    )
    .await;
    let second: Value = call(
        &server,
        Method::POST,
        &format!(
            "/v1/applications/{}/runtime-auth",
            other["id"].as_str().unwrap()
        ),
        Some(&identity),
        Some(json!({})),
    )
    .await
    .assert_success()
    .json();
    assert_ne!(
        first["virtual_user_id"], second["virtual_user_id"],
        "external audiences have separate private identity and memory"
    );
    let member = server
        .db
        .create_user(everruns_server::storage::CreateUserRow {
            email: "alice@example.com".into(),
            name: "Alice".into(),
            avatar_url: None,
            roles: vec!["user".into()],
            password_hash: None,
            email_verified: true,
            auth_provider: None,
            auth_provider_id: None,
            external_id: Some("alice".into()),
        })
        .await
        .unwrap();
    server
        .db
        .ensure_membership(member.id, DEFAULT_ORG_ID, "member")
        .await
        .unwrap();
    let expected = server
        .db
        .default_virtual_user(DEFAULT_ORG_ID, member.id)
        .await
        .unwrap();
    let mut org_input = json!({"name":app["name"],"slug":app["slug"],"description":app["description"],"config":app["config"],"resources":app["resources"],"version":app["version"]});
    org_input["config"]["membership"] = json!("org_users");
    server
        .patch(
            &format!("/v1/platform/applications/{}", app["id"].as_str().unwrap()),
            org_input,
        )
        .await
        .assert_success();
    let shared: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&identity),
        Some(json!({})),
    )
    .await
    .assert_success()
    .json();
    assert_eq!(
        shared["virtual_user_id"],
        expected.id.to_string(),
        "organization mode reuses the member's account"
    );
    let member_claims = everruns_server::auth::jwt::JwtService::new(
        everruns_server::auth::AuthConfig::default().jwt,
    )
    .validate_runtime_token(shared["access_token"].as_str().unwrap())
    .unwrap();
    assert!(member_claims.application.is_some());
}

#[tokio::test]
async fn application_resource_creation_rolls_back_and_memory_mounts_follow_current_grants() {
    let server = TestServer::in_memory().await;
    let application: Value = server
        .post("/v1/platform/applications", input(json!([])))
        .await
        .assert_success()
        .json();
    let id = application["id"].as_str().unwrap();
    let agent:Value=server.post("/v1/platform/agents",json!({"name":format!("app-atomic-{}",uuid::Uuid::new_v4().simple()),"system_prompt":"Help"})).await.assert_success().json();
    let agent = agent["id"].as_str().unwrap();
    let path = format!("/v1/platform/applications/{id}/resources");
    server.post(&path,json!({"version":1,"kind":"chat","name":"Writer","slug":"invalid/path","agent_id":agent})).await.assert_status(StatusCode::BAD_REQUEST);
    let channels: Value = server
        .get(&format!("/v1/platform/agents/{agent}/channels"))
        .await
        .assert_success()
        .json();
    assert!(
        channels.as_array().unwrap().is_empty(),
        "a rejected attach cannot leave an independently published chat"
    );
    let app: Value = server
        .post(
            &path,
            json!({"version":1,"kind":"chat","name":"Writer","slug":"writer","agent_id":agent}),
        )
        .await
        .assert_success()
        .json();
    let channel = app["resources"][0]["resource_id"]
        .as_str()
        .unwrap()
        .to_string();
    let saved_chat: Value = server
        .get(&format!("/v1/platform/agents/{agent}/channels/{channel}"))
        .await
        .assert_success()
        .json();
    assert_eq!(
        saved_chat["channel_config"]["membership"], "org_users",
        "detaching a new Chat must not open its standalone audience"
    );
    let app: Value = server
        .post(
            &path,
            json!({"version":2,"kind":"memory","name":"Handbook","slug":"handbook"}),
        )
        .await
        .assert_success()
        .json();
    // A resource label ("Handbook") is not a valid memory store name, so the
    // created store is named for its path: /memory/handbook.
    let memory_id = app["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["slug"] == "handbook")
        .and_then(|r| r["resource_id"].as_str())
        .unwrap();
    let created_memory: Value = server
        .get(&format!("/v1/platform/memories/{memory_id}"))
        .await
        .assert_success()
        .json();
    assert_eq!(created_memory["name"], "handbook");
    let app = server
        .db
        .set_application_status(
            DEFAULT_ORG_ID,
            id.parse().unwrap(),
            app["version"].as_i64().unwrap(),
            "published",
        )
        .await
        .unwrap();
    let mut app = serde_json::to_value(app).unwrap();
    let credential = token(&server, &app, "alice").await;
    assert!(
        everruns_server::auth::jwt::JwtService::new(
            everruns_server::auth::AuthConfig::default().jwt
        )
        .validate_access_token(&credential)
        .is_err()
    );
    let session: Value = call(
        &server,
        Method::POST,
        &format!("/v1/channels/{channel}/sessions"),
        Some(&credential),
        Some(json!({})),
    )
    .await
    .assert_success()
    .json();
    let session: everruns_contracts::typed_id::SessionId =
        session["id"].as_str().unwrap().parse().unwrap();
    let router = everruns_server::domains::session_files::memory_mounts::MemoryMountRouter::new(
        server.db.clone(),
    );
    let (mount, inner) = router
        .route(session.uuid(), "/application/memory/handbook/notes.md")
        .await
        .expect("Application memory is a live agent mount");
    assert!(mount.readonly);
    assert_eq!(inner, "/notes.md");
    let ctx = everruns_server::domains::common::Ctx::new(
        everruns_core::Caller::internal(DEFAULT_ORG_ID),
        server.db.clone(),
        std::sync::Arc::new(everruns_server::services::CapabilityService::new(
            server.db.clone(),
            None,
        )),
        None,
        std::sync::Arc::new(everruns_core::DefaultPermissionResolver),
    );
    let write = json!({"session_id":session,"op":"write","path":"/application/memory/handbook/notes.md","content":"Shared knowledge"});
    let answer = everruns_server::domains::data_plane::memory::answer(&ctx, &write).await;
    assert!(
        answer.get("error").is_some(),
        "read-only applies on v2 too: {answer}"
    );

    app["resources"][1]["writable"] = json!(true);
    let body = json!({"name":app["name"],"slug":app["slug"],"description":app["description"],"config":app["config"],"resources":app["resources"],"version":app["version"]});
    let updated: Value = server
        .patch(&format!("/v1/platform/applications/{id}"), body)
        .await
        .assert_success()
        .json();
    let (mount, _) = router
        .route(session.uuid(), "/application/memory/handbook/notes.md")
        .await
        .unwrap();
    assert!(
        !mount.readonly,
        "an existing session sees current grants without a stale cache"
    );
    let answer = everruns_server::domains::data_plane::memory::answer(&ctx, &write).await;
    assert_eq!(answer["ok"]["path"], write["path"], "{answer}");
    let listing = everruns_server::domains::data_plane::memory::answer(
        &ctx,
        &json!({"session_id":session,"op":"list","path":"/application/memory"}),
    )
    .await;
    assert_eq!(
        listing["ok"][0]["path"], "/application/memory/handbook",
        "{listing}"
    );
    server
        .post(
            &format!("/v1/platform/applications/{id}/status"),
            json!({"version":updated["version"],"status":"draft"}),
        )
        .await
        .assert_success();
    assert!(
        router
            .route(session.uuid(), "/application/memory/handbook/notes.md")
            .await
            .is_none()
    );
    let denied = everruns_server::domains::data_plane::memory::answer(&ctx, &write).await;
    assert!(
        denied["error"]
            .as_str()
            .unwrap()
            .contains("not in this session's Memory")
    );
}

#[tokio::test]
async fn application_rejects_foreign_organization_resources_atomically() {
    let server = TestServer::in_memory().await;
    let room: Value = server
        .post("/v1/platform/rooms", json!({"name":"Private source room"}))
        .await
        .assert_success()
        .json();
    let other = server
        .db
        .create_organization(everruns_server::storage::CreateOrganizationRow {
            public_id: format!("org_{}", uuid::Uuid::new_v4().simple()),
            name: "Other tenant".into(),
            created_by: None,
        })
        .await
        .unwrap();
    let mut request: ApplicationInput = serde_json::from_value(input(
        json!([{"kind":"room","slug":"private","name":"Private","resource_id":room["id"]}]),
    ))
    .unwrap();
    request.prepare().unwrap();
    let id = ApplicationId::new();
    assert!(
        server
            .db
            .save_application(other.org_id, id, request, None)
            .await
            .is_err()
    );
    assert!(
        server
            .db
            .application(other.org_id, id)
            .await
            .unwrap()
            .is_none(),
        "failed binding rolls back the Application too"
    );
    assert!(
        server
            .db
            .list_applications(other.org_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn runtime_creation_serializes_retries_and_quota_and_rolls_back_failed_invites() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let grant = agent_grant(&server, &app, "manager", true).await;
    let access = agent_access(&server, &app, &grant).await;
    let body = json!({"name":"Concurrent","slug":"concurrent","idempotency_key":"same"});
    let (one, two) = tokio::join!(
        operation(&server, &app, &access, "room_create", body.clone()),
        operation(&server, &app, &access, "room_create", body)
    );
    assert_eq!(one, two);
    sqlx::query("UPDATE applications SET config=jsonb_set(config,'{collaboration,max_active_rooms}','1') WHERE id=$1").bind(app["id"].as_str().unwrap().parse::<ApplicationId>().unwrap().uuid()).execute(server.db.database().pool()).await.unwrap();
    collaboration_status(
        &server,
        &app,
        &access,
        "room_create",
        json!({"name":"Over quota","slug":"over-quota","idempotency_key":"quota"}),
        StatusCode::TOO_MANY_REQUESTS,
    )
    .await;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM application_rooms WHERE application_id=$1")
            .bind(
                app["id"]
                    .as_str()
                    .unwrap()
                    .parse::<ApplicationId>()
                    .unwrap()
                    .uuid(),
            )
            .fetch_one(server.db.database().pool())
            .await
            .unwrap();
    assert_eq!(count, 1);
    operation(
        &server,
        &app,
        &access,
        "room_archive",
        json!({"slug":"concurrent"}),
    )
    .await;
    collaboration_status(&server,&app,&access,"room_create",json!({"name":"Bad invite","slug":"bad-invite","idempotency_key":"bad","participants":[uuid::Uuid::now_v7()]}),StatusCode::NOT_FOUND).await;
    let absent = operation(&server, &app, &access, "room_list", json!({})).await;
    assert!(absent["data"].as_array().unwrap().is_empty());
    operation(
        &server,
        &app,
        &access,
        "room_create",
        json!({"name":"Replacement","slug":"replacement","idempotency_key":"replacement"}),
    )
    .await;
}

#[tokio::test]
async fn suspension_expiration_and_publisher_policy_stop_existing_agent_tokens() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let grant = agent_grant(&server, &app, "suspended", true).await;
    let access = agent_access(&server, &app, &grant).await;
    let participant = grant["participant"]["id"].as_str().unwrap();
    let path = format!(
        "/v1/platform/applications/{}/participants/{participant}",
        app["id"].as_str().unwrap()
    );
    server
        .patch(
            &path,
            json!({"active":false,"can_post":true,"can_create":true,"can_invite":true}),
        )
        .await
        .assert_success();
    collaboration_status(
        &server,
        &app,
        &access,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    server
        .patch(
            &path,
            json!({"active":true,"can_post":true,"can_create":true,"can_invite":true}),
        )
        .await
        .assert_success();
    operation(&server, &app, &access, "whoami", json!({})).await;
    sqlx::query("UPDATE applications SET config=jsonb_set(config,'{collaboration,external_agents}','false') WHERE id=$1").bind(app["id"].as_str().unwrap().parse::<ApplicationId>().unwrap().uuid()).execute(server.db.database().pool()).await.unwrap();
    collaboration_status(
        &server,
        &app,
        &access,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    sqlx::query("UPDATE applications SET config=jsonb_set(config,'{collaboration,external_agents}','true') WHERE id=$1").bind(app["id"].as_str().unwrap().parse::<ApplicationId>().unwrap().uuid()).execute(server.db.database().pool()).await.unwrap();
    sqlx::query(
        "UPDATE application_agent_grants SET expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(
        grant["grant_id"]
            .as_str()
            .unwrap()
            .parse::<uuid::Uuid>()
            .unwrap(),
    )
    .execute(server.db.database().pool())
    .await
    .unwrap();
    collaboration_status(
        &server,
        &app,
        &access,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
}

#[tokio::test]
async fn replacement_installations_preserve_identity_and_inventory_excludes_secret_material() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    let initial = agent_grant(&server, &app, "durable-agent", true).await;
    let old = agent_access(&server, &app, &initial).await;
    operation(
        &server,
        &app,
        &old,
        "room_create",
        json!({"name":"Durable","slug":"durable","idempotency_key":"room"}),
    )
    .await;
    let base = format!("/v1/platform/applications/{}", app["id"].as_str().unwrap());
    let replacement: Value = server
        .post(
            &format!(
                "{base}/participants/{}/agent-grants",
                initial["participant"]["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert_eq!(initial["participant"], replacement["participant"]);
    assert_ne!(initial["secret"], replacement["secret"]);
    let new = agent_access(&server, &app, &replacement).await;
    let inventory: Value = server
        .get(&format!("{base}/agent-grants"))
        .await
        .assert_success()
        .json();
    assert_eq!(inventory.as_array().unwrap().len(), 2);
    assert!(!inventory.to_string().contains("secret"));
    server
        .delete(&format!(
            "{base}/agent-grants/{}",
            initial["grant_id"].as_str().unwrap()
        ))
        .await
        .assert_success();
    collaboration_status(
        &server,
        &app,
        &old,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let room = operation(&server, &app, &new, "room_get", json!({"slug":"durable"})).await;
    assert_eq!(room["slug"], "durable");
}

#[tokio::test]
async fn application_mcp_uses_only_bound_consumer_chats_and_stops_when_unpublished() {
    let server = TestServer::in_memory().await;
    let channel = chat(&server).await;
    let app = publish_fixture(
        &server,
        input(json!([{"kind":"chat","slug":"planner","name":"Planner","resource_id":channel}])),
    )
    .await;
    let id = app["id"]
        .as_str()
        .unwrap()
        .parse::<ApplicationId>()
        .unwrap();
    let path = format!("/mcp/applications/{id}");
    let metadata: Value = server
        .get(&format!("/.well-known/oauth-protected-resource{path}"))
        .await
        .assert_success()
        .json();
    let resource = metadata["resource"].as_str().unwrap();
    let user = server
        .db
        .get_user(everruns_server::auth::middleware::AuthUser::anonymous().id)
        .await
        .unwrap()
        .unwrap();
    let jwt = everruns_server::auth::jwt::JwtService::new(
        everruns_server::auth::AuthConfig::default().jwt,
    );
    let bearer = jwt
        .generate_mcp_access_token(user.id, &user.email, &user.name, &[], resource)
        .unwrap();
    call(&server, Method::GET, &path, Some(&bearer), None)
        .await
        .assert_status(StatusCode::METHOD_NOT_ALLOWED);
    let request = |chat: &str| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"app_action","arguments":{"action":"sessions.create","chat":chat}}});
    let created: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&bearer),
        Some(request("planner")),
    )
    .await
    .assert_success()
    .json();
    assert!(
        created["result"]["structuredContent"]["id"]
            .as_str()
            .unwrap()
            .starts_with("session_"),
        "{created}"
    );
    let unknown: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&bearer),
        Some(request("another-app")),
    )
    .await
    .assert_success()
    .json();
    assert_eq!(unknown["result"]["isError"], true);
    let standalone_resource =
        resource.split("/mcp/").next().unwrap().to_string() + "/mcp/work-chats/" + &channel;
    let standalone = jwt
        .generate_mcp_access_token(user.id, &user.email, &user.name, &[], &standalone_resource)
        .unwrap();
    call(
        &server,
        Method::POST,
        &format!("/mcp/work-chats/{channel}"),
        Some(&standalone),
        Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
    let changed = server
        .db
        .set_application_status(
            DEFAULT_ORG_ID,
            id,
            app["version"].as_i64().unwrap(),
            "draft",
        )
        .await
        .unwrap();
    assert_eq!(changed.status, "draft");
    call(
        &server,
        Method::POST,
        &path,
        Some(&bearer),
        Some(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})),
    )
    .await
    .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn application_slugs_are_org_scoped_and_hosts_remain_stable() {
    let server = TestServer::in_memory().await;
    let body = input(json!([]));
    let app: Value = server
        .post("/v1/platform/applications", body.clone())
        .await
        .assert_success()
        .json();
    let id: ApplicationId = app["id"].as_str().unwrap().parse().unwrap();
    let original = server
        .db
        .application(DEFAULT_ORG_ID, id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        original
            .default_host_label
            .starts_with(&format!("{}-", original.slug))
    );
    let suffix = original.default_host_label.rsplit('-').next().unwrap();
    assert_eq!(suffix.len(), 12);
    assert!(suffix.bytes().all(|c| c.is_ascii_hexdigit()));
    assert!(app["url_aliases"].as_array().unwrap().is_empty());
    server
        .post("/v1/platform/applications", body.clone())
        .await
        .assert_status(StatusCode::CONFLICT);

    let other = server
        .db
        .create_organization(everruns_server::storage::CreateOrganizationRow {
            public_id: format!("org_{}", uuid::Uuid::new_v4().simple()),
            name: "Other organization".into(),
            created_by: None,
        })
        .await
        .unwrap();
    let other_id = ApplicationId::new();
    server
        .db
        .save_application(
            other.org_id,
            other_id,
            serde_json::from_value(body.clone()).unwrap(),
            None,
        )
        .await
        .unwrap();
    let other_row = server
        .db
        .application(other.org_id, other_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other_row.slug, original.slug);
    assert_ne!(other_row.default_host_label, original.default_host_label);
    server
        .get(&format!("/v1/platform/applications/{other_id}"))
        .await
        .assert_status(StatusCode::NOT_FOUND);

    let mut renamed = body.clone();
    renamed["name"] = json!("Renamed studio");
    renamed["version"] = json!(1);
    server
        .patch(&format!("/v1/platform/applications/{id}"), renamed)
        .await
        .assert_success();
    assert_eq!(
        server
            .db
            .application(DEFAULT_ORG_ID, id)
            .await
            .unwrap()
            .unwrap()
            .default_host_label,
        original.default_host_label
    );
    server
        .db
        .set_application_status(DEFAULT_ORG_ID, id, 2, "published")
        .await
        .unwrap();
    server
        .get(&format!(
            "/v1/application-hosts/{}",
            original.default_host_label
        ))
        .await
        .assert_success();
    server
        .get(&format!("/v1/application-hosts/{}", original.slug))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .db
        .set_application_status(DEFAULT_ORG_ID, id, 3, "draft")
        .await
        .unwrap();
    server
        .get(&format!(
            "/v1/application-hosts/{}",
            original.default_host_label
        ))
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn application_address_migration_preserves_aliases_and_revocation() {
    use everruns_server::storage::Database;
    // The historical fixture helper replays the pre-baseline legacy history.
    // Start empty and apply current timestamped migrations up to this change.
    let fixture = crate::test_harness::database_migrated_before(0).await;
    let mut migrator = everruns_server::setup::migrations::migrator();
    migrator.migrations = migrator
        .migrations
        .iter()
        .filter(|migration| migration.version < 20261130003937)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    migrator.run(&fixture.pool).await.unwrap();
    let org: i64 = sqlx::query_scalar(
        "INSERT INTO organizations(public_id,name) VALUES($1,'Address migration') RETURNING org_id",
    )
    .bind(format!("org_{}", uuid::Uuid::new_v4().simple()))
    .fetch_one(&fixture.pool)
    .await
    .unwrap();
    let id = ApplicationId::new();
    let legacy = format!("studio-{}", uuid::Uuid::new_v4().simple());
    sqlx::query("INSERT INTO applications(id,org_id,slug,name,status,config) VALUES($1,$2,$3,'Studio','published',$4)")
        .bind(id.uuid()).bind(org).bind(&legacy).bind(json!({"membership":"open"})).execute(&fixture.pool).await.unwrap();
    // Keep one physical connection alive across the schema change. Even an
    // empty result prepares SELECT *, whose cached result type changes when
    // the migration adds a column. Workers and standalone Work Chats keep
    // using these lookups during a coordinated API cutover.
    let runtime_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .max_lifetime(None)
        .idle_timeout(None)
        .connect(&fixture.url())
        .await
        .unwrap();
    let runtime_db = Database::new(runtime_pool.clone());
    let session = everruns_contracts::typed_id::SessionId::new();
    let channel = uuid::Uuid::new_v4();
    assert!(
        runtime_db
            .application_for_session(org, session)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        runtime_db
            .application_for_channel(channel)
            .await
            .unwrap()
            .is_none()
    );
    sqlx::raw_sql(include_str!(
        "../../migrations/20261130003937_application_host_bindings.sql"
    ))
    .execute(&fixture.pool)
    .await
    .unwrap();
    assert!(
        runtime_db
            .application_for_session(org, session)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        runtime_db
            .application_for_channel(channel)
            .await
            .unwrap()
            .is_none()
    );
    runtime_pool.close().await;
    let db = Database::new(fixture.pool.clone());
    let row = db.application(org, id).await.unwrap().unwrap();
    assert_ne!(row.default_host_label, legacy);
    assert_eq!(
        db.application_by_host(&legacy).await.unwrap().unwrap().id,
        id.uuid()
    );
    assert_eq!(
        db.application_by_host(&row.default_host_label)
            .await
            .unwrap()
            .unwrap()
            .id,
        id.uuid()
    );
    // A second Application cannot claim an old address, even in another org.
    let conflicting = sqlx::query(
        "INSERT INTO application_host_bindings(host_label,application_id) VALUES($1,$2)",
    )
    .bind(&legacy)
    .bind(ApplicationId::new().uuid())
    .execute(&fixture.pool)
    .await
    .unwrap_err();
    assert!(
        conflicting
            .as_database_error()
            .unwrap()
            .is_unique_violation()
    );
    db.set_application_status(org, id, 1, "archived")
        .await
        .unwrap();
    assert!(db.application_by_host(&legacy).await.unwrap().is_none());
    assert!(
        db.application_by_host(&row.default_host_label)
            .await
            .unwrap()
            .is_none()
    );
    db.set_application_status(org, id, 2, "draft")
        .await
        .unwrap();
    db.set_application_status(org, id, 3, "published")
        .await
        .unwrap();
    assert_eq!(
        db.application_by_host(&legacy).await.unwrap().unwrap().id,
        id.uuid()
    );
}
