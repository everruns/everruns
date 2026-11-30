//! Publication-scoped MCP and consumer widget boundaries.
use crate::agent_api_channel_test::call;
use crate::test_harness::TestServer;
use crate::work_chat_test::{consumer_token, publish, setup};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

#[tokio::test]
async fn work_chat_mcp_widgets_recheck_caller_channel_and_publication() {
    use everruns_contracts::typed_id::{EventId, SessionId};
    let server = TestServer::in_memory().await;
    let channel = setup(&server, json!([]), "multi_chat").await;
    publish(&server, &channel).await.assert_success();
    let alice = consumer_token(&server, &channel, "widget-alice").await;
    let bob = consumer_token(&server, &channel, "widget-bob").await;
    let base = format!("/v1/channels/{}", channel.channel_id);
    let session: Value = call(
        &server,
        Method::POST,
        &format!("{base}/sessions"),
        Some(&alice),
        Some(json!({})),
    )
    .await
    .assert_status(StatusCode::CREATED)
    .json();
    let session = session["id"]
        .as_str()
        .unwrap()
        .parse::<SessionId>()
        .unwrap();
    let stored = server
        .db
        .get_session(everruns_core::DEFAULT_ORG_ID, session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.hints.as_ref().unwrap()["ask_user"], true);
    for _ in 0..100 {
        server
            .db
            .create_event(everruns_server::storage::CreateEventRow {
                session_id: session,
                event_type: "future.private_event".into(),
                ts: chrono::Utc::now(),
                context: json!({}),
                data: json!({"secret":"CANARY"}),
                metadata: None,
                tags: None,
            })
            .await
            .unwrap();
    }
    for (context, arguments) in [
        (json!({"turn_id":"other"}), json!({"secret":"CANARY"})),
        (json!({}), json!({"metric":"orders"})),
    ] {
        server.db.create_event(everruns_server::storage::CreateEventRow{session_id:session,event_type:"tool.started".into(),ts:chrono::Utc::now(),context,data:json!({"tool_call":{"id":"widget","name":"mcp_missing__chart","arguments":arguments}}),metadata:None,tags:None}).await.unwrap();
    }
    let completed = everruns_core::events::ToolCompletedData::success(
        "widget".into(), "mcp_missing__chart".into(), vec![], None,
    ).with_details(Some(json!({"secret":"CANARY","mcp_app":{"server":"missing","tool":"chart","resource_uri":"ui://chart","structured_content":{"label":"Public chart"}}})));
    let event = server
        .db
        .create_event(everruns_server::storage::CreateEventRow {
            session_id: session,
            event_type: "tool.completed".into(),
            ts: chrono::Utc::now(),
            context: json!({}),
            data: serde_json::to_value(completed).unwrap(),
            metadata: None,
            tags: None,
        })
        .await
        .unwrap();
    assert_eq!(
        server
            .db
            .mcp_app_tool_input(session, event.id)
            .await
            .unwrap(),
        Some(json!({"metric":"orders"}))
    );
    assert_eq!(
        server
            .db
            .mcp_app_tool_input(SessionId::new(), event.id)
            .await
            .unwrap(),
        None
    );
    let first: Value = call(
        &server,
        Method::GET,
        &format!("{base}/sessions/{session}/events"),
        Some(&alice),
        None,
    )
    .await
    .assert_success()
    .json();
    assert_eq!(first["data"], json!([]));
    assert_eq!(first["has_more"], true);
    let cursor = first["next_sequence"]
        .as_i64()
        .expect("cursor crosses unsupported private rows");
    let events: Value = call(
        &server,
        Method::GET,
        &format!("{base}/sessions/{session}/events?after_sequence={cursor}"),
        Some(&alice),
        None,
    )
    .await
    .assert_success()
    .json();
    assert!(events.to_string().contains("Public chart"));
    assert!(!events.to_string().contains("CANARY"));
    let widget = format!("{base}/sessions/{session}/mcp-apps/{}", event.id);
    for (suffix, method, body) in [
        ("view", Method::GET, None),
        ("tools-call", Method::POST, Some(json!({"name":"chart"}))),
        (
            "resources-read",
            Method::POST,
            Some(json!({"uri":"ui://chart"})),
        ),
    ] {
        call(
            &server,
            method.clone(),
            &format!("{widget}/{suffix}"),
            Some(&bob),
            body.clone(),
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
        call(&server, method, &format!("{widget}/{suffix}"), None, body)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
    call(
        &server,
        Method::GET,
        &format!("{base}/sessions/{session}/mcp-apps/{}/view", EventId::new()),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::NOT_FOUND);
    server
        .post(
            &format!(
                "/v1/platform/agents/{}/channels/{}/unpublish",
                channel.agent_id, channel.channel_id
            ),
            json!({}),
        )
        .await
        .assert_success();
    call(
        &server,
        Method::GET,
        &format!("{widget}/view"),
        Some(&alice),
        None,
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn published_mcp_never_accepts_another_publication_or_workspace_token() {
    let server = TestServer::in_memory().await;
    let channel = setup(&server, json!([]), "multi_chat").await;
    let other = setup(&server, json!([]), "multi_chat").await;
    publish(&server, &channel).await.assert_success();
    publish(&server, &other).await.assert_success();
    let path = format!("/mcp/work-chats/{}", channel.channel_id);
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
    let token = jwt
        .generate_mcp_access_token(user.id, &user.email, &user.name, &[], resource)
        .unwrap();
    call(&server, Method::GET, &path, None, None)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let stream = call(&server, Method::GET, &path, Some(&token), None)
        .await
        .assert_status(StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(stream.headers()["allow"], "POST");
    let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let list: Value = call(
        &server,
        Method::POST,
        &path,
        Some(&token),
        Some(rpc.clone()),
    )
    .await
    .assert_success()
    .json();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for (name, read_only, open_world) in [
        ("app_open", false, true),
        ("app_status", true, false),
        ("app_action", false, true),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only);
        assert_eq!(tool["annotations"]["openWorldHint"], open_world);
    }

    assert!(
        tools
            .iter()
            .all(|t| t["name"].as_str().unwrap().starts_with("app_"))
    );
    call(
        &server,
        Method::POST,
        &format!("/mcp/work-chats/{}", other.channel_id),
        Some(&token),
        Some(rpc.clone()),
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    let root = resource.split("/mcp/").next().unwrap().to_string() + "/mcp";
    let workspace = jwt
        .generate_mcp_access_token(user.id, &user.email, &user.name, &[], &root)
        .unwrap();
    call(
        &server,
        Method::POST,
        &path,
        Some(&workspace),
        Some(rpc.clone()),
    )
    .await
    .assert_status(StatusCode::UNAUTHORIZED);
    call(&server, Method::GET, &path, Some(&workspace), None)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let create:Value=call(&server,Method::POST,&path,Some(&token),Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"app_action","arguments":{"action":"sessions.create"}}}))).await.assert_success().json();
    assert!(
        create["result"]["structuredContent"]["id"]
            .as_str()
            .unwrap()
            .starts_with("session_"),
        "{create}"
    );
    let forbidden:Value=call(&server,Method::POST,&path,Some(&token),Some(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"app_action","arguments":{"action":"/v1/platform/agents"}}}))).await.assert_success().json();
    assert_eq!(forbidden["result"]["isError"], true);
    server
        .post(
            &format!(
                "/v1/platform/agents/{}/channels/{}/unpublish",
                channel.agent_id, channel.channel_id
            ),
            json!({}),
        )
        .await
        .assert_success();
    call(&server, Method::POST, &path, Some(&token), Some(rpc))
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn published_mcp_oauth_preserves_resource_through_consent_code_and_refresh() {
    let server = TestServer::in_memory().await;
    let channel = setup(&server, json!([]), "multi_chat").await;
    publish(&server, &channel).await.assert_success();
    let metadata: Value = server
        .get(&format!(
            "/.well-known/oauth-protected-resource/mcp/work-chats/{}",
            channel.channel_id
        ))
        .await
        .assert_success()
        .json();
    let resource = metadata["resource"].as_str().unwrap();
    let client:Value=server.post("/oauth/register",json!({"client_name":"Published app test","redirect_uris":["http://localhost:9999/callback"]})).await.assert_status(StatusCode::CREATED).json();
    let client = client["client_id"].as_str().unwrap();
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let fields = [
        ("client_id", client),
        ("redirect_uri", "http://localhost:9999/callback"),
        ("response_type", "code"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", "published"),
        ("scope", "mcp"),
        ("resource", resource),
    ];
    let encode = |fields: &[(&str, &str)]| {
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields.iter().copied())
            .finish()
    };
    let page = server
        .get(&format!("/oauth/authorize?{}", encode(&fields)))
        .await
        .assert_success()
        .text();
    assert!(page.contains("Use only the published experience"));
    assert!(!page.contains("across all organizations"));
    let csrf = page
        .split("name=\"csrf_token\" value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mut approved = fields.to_vec();
    approved.push(("csrf_token", csrf));
    let mut tampered = approved.clone();
    tampered.retain(|(key, _)| *key != "resource");
    server
        .request_raw(
            Method::POST,
            "/oauth/authorize",
            vec![("content-type", "application/x-www-form-urlencoded")],
            encode(&tampered).into_bytes(),
        )
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let consent = server
        .request_raw(
            Method::POST,
            "/oauth/authorize",
            vec![("content-type", "application/x-www-form-urlencoded")],
            encode(&approved).into_bytes(),
        )
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let location = consent.headers().get("location").unwrap().to_str().unwrap();
    let code = url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == "code")
        .unwrap()
        .1
        .to_string();
    let form = encode(&[
        ("grant_type", "authorization_code"),
        ("client_id", client),
        ("code", &code),
        ("redirect_uri", "http://localhost:9999/callback"),
        ("code_verifier", verifier),
        ("resource", resource),
    ]);
    let token: Value = server
        .request_raw(
            Method::POST,
            "/oauth/token",
            vec![("content-type", "application/x-www-form-urlencoded")],
            form.into_bytes(),
        )
        .await
        .assert_success()
        .json();
    let jwt = everruns_server::auth::jwt::JwtService::new(
        everruns_server::auth::AuthConfig::default().jwt,
    );
    assert!(
        jwt.validate_mcp_access_token(token["access_token"].as_str().unwrap(), resource)
            .is_ok()
    );
    let root = resource.split("/mcp/").next().unwrap().to_string() + "/mcp";
    assert!(
        jwt.validate_mcp_access_token(token["access_token"].as_str().unwrap(), &root)
            .is_err()
    );
    let refresh = token["refresh_token"].as_str().unwrap();
    let wrong = encode(&[
        ("grant_type", "refresh_token"),
        ("client_id", client),
        ("refresh_token", refresh),
        ("resource", &root),
    ]);
    server
        .request_raw(
            Method::POST,
            "/oauth/token",
            vec![("content-type", "application/x-www-form-urlencoded")],
            wrong.into_bytes(),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let correct = encode(&[
        ("grant_type", "refresh_token"),
        ("client_id", client),
        ("refresh_token", refresh),
    ]);
    let refreshed: Value = server
        .request_raw(
            Method::POST,
            "/oauth/token",
            vec![("content-type", "application/x-www-form-urlencoded")],
            correct.into_bytes(),
        )
        .await
        .assert_success()
        .json();
    assert!(
        jwt.validate_mcp_access_token(refreshed["access_token"].as_str().unwrap(), resource)
            .is_ok()
    );
}
