//! Participant admission, runtime room creation and durable collaboration.
use super::*;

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
async fn enrolled_agent_handles_fit_room_membership_bounds() {
    let server = TestServer::in_memory().await;
    let app = collaboration_fixture(&server).await;
    server
        .post(
            &format!(
                "/v1/platform/applications/{}/agent-grants",
                app["id"].as_str().unwrap()
            ),
            json!({"name":"Too long","handle":"a".repeat(41)}),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let handle = "a".repeat(40);
    let grant = agent_grant(&server, &app, &handle, true).await;
    let token = agent_access(&server, &app, &grant).await;
    let room = operation(
        &server,
        &app,
        &token,
        "room_create",
        json!({"name":"Boundary","slug":"boundary","idempotency_key":"boundary"}),
    )
    .await;
    assert_eq!(room["members"][0]["handle"], handle);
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
    let bindings: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM actor_bindings WHERE provider='application_agent' AND realm=$1",
    )
    .bind(app["id"].as_str().unwrap())
    .fetch_one(&server.pool)
    .await
    .unwrap();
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
    let creator: uuid::Uuid = alice["participant"]["identity_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    sqlx::query("DELETE FROM actors WHERE id=$1")
        .bind(creator)
        .execute(&server.pool)
        .await
        .unwrap();
    let creator: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT creator_id FROM application_rooms WHERE room_id=$1")
            .bind(
                room["room_id"]
                    .as_str()
                    .unwrap()
                    .parse::<everruns_contracts::typed_id::RoomId>()
                    .unwrap()
                    .uuid(),
            )
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert!(
        creator.is_none(),
        "a shared room survives its creator's purge"
    );
    assert_eq!(
        operation(
            &server,
            &app,
            &b,
            "room_read_file",
            json!({"slug":"launch","path":"/plan.md"})
        )
        .await["content"],
        "Reviewed plan"
    );
    collaboration_status(
        &server,
        &app,
        &a,
        "whoami",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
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
    // Erase the records that own collaboration metadata. This exercises the
    // purge cascades with populated grants, deliveries, receipts and outbound
    // work, without erasing the fixture's unrelated protected catalog.
    let mut tx = server.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL app.session_purge='true'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM event_sequences WHERE session_id=$1 FOR UPDATE")
        .bind(session)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(session)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM room_messages WHERE room_id=$1")
        .bind(
            room["room_id"]
                .as_str()
                .unwrap()
                .parse::<everruns_contracts::typed_id::RoomId>()
                .unwrap()
                .uuid(),
        )
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM applications WHERE id=$1")
        .bind(
            app["id"]
                .as_str()
                .unwrap()
                .parse::<ApplicationId>()
                .unwrap()
                .uuid(),
        )
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for query in [
        "SELECT count(*) FROM application_participants",
        "SELECT count(*) FROM application_agent_grants",
        "SELECT count(*) FROM application_access_audit",
        "SELECT count(*) FROM application_rooms",
        "SELECT count(*) FROM application_deliveries",
        "SELECT count(*) FROM application_room_wakes",
        "SELECT count(*) FROM application_room_wake_receipts",
        "SELECT count(*) FROM application_room_outbound",
    ] {
        let count: i64 = sqlx::query_scalar(query)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "owner purge left rows: {query}");
    }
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
