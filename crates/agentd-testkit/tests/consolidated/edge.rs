//! The edge router against a live fleet and a fake control plane (data
//! plane v2, step 8): one URL, a v2 org's session calls served by the data
//! plane with an org token the edge exchanged for the caller's own
//! credential, records and everything else passed to the control plane.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::sync::Arc;
use std::time::Duration;

use everruns_agentd::dp::ConfigUpdate;
use everruns_agentd::node_control::ControlPlane;
use everruns_agentd::org_token::OrgTokens;
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_edge::Edge;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::Fleet;

const ORG: &str = "org-a";
const LINK: &str = "link-secret";

struct Setup {
    fleet: Fleet,
    cp: FakeCp,
    edge: String,
    /// A session of `ORG` on the data plane.
    session: String,
}

async fn setup() -> Setup {
    let cp = FakeCp::start().await.unwrap();
    cp.set_link_token(LINK);
    cp.set_balance(ORG, 10_000_000);
    let mut link = ControlPlane::new(cp.url.clone());
    link.token = Some(LINK.into());
    link.jwks_url = Some(cp.jwks_url());
    let dp_key = everruns_contracts::dataplane_seal::random_key();
    link.dp_key = Some(everruns_agentd::node_control::DpKey(dp_key));
    let mut fleet = Fleet::start_with_install(Some(link)).await;
    fleet.executor(1).set_dp_key(dp_key);
    let data_key = everruns_contracts::dataplane_seal::random_key();
    cp.ensure_namespace(&fleet.base(), ORG, &data_key)
        .await
        .unwrap();
    let mut package = everruns_agentd_testkit::definition("echo").unwrap();
    package["name"] = json!("helper");
    let update = ConfigUpdate {
        epoch: 1,
        version: 1,
        base_version: 0,
        changes: vec![
            json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": package }),
        ],
    };
    cp.push(&fleet.base(), ORG, &data_key, &update)
        .await
        .unwrap();

    let tokens = Arc::new(OrgTokens::new(Some(cp.jwks_url()), Some("dp-local".into())));
    // The edge is a client of the fleet's session API, as any other is.
    let edge = Edge::new(&fleet.base(), &cp.url, tokens);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = edge.router();
    tokio::spawn(async move { axum::serve(listener, app).await });

    // The control plane creates the org's session in its namespace.
    let (status, created) = cp
        .call(
            &fleet.base(),
            Method::POST,
            &format!("/v1/namespaces/{ORG}/sessions"),
            &json!({ "agent_id": "helper" }),
        )
        .await
        .unwrap();
    assert!(status.is_success(), "{created}");
    let session = created["id"].as_str().unwrap().to_owned();
    Setup {
        fleet,
        cp,
        edge: url,
        session,
    }
}

impl Setup {
    /// `method` `path` through the edge, with `headers`.
    async fn call(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self
            .fleet
            .http
            .request(method, format!("{}{path}", self.edge));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let reply = request.send().await.unwrap();
        let status = reply.status();
        let text = reply.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    async fn events(&self, credential: &str) -> (StatusCode, Value) {
        self.call(
            Method::GET,
            &format!("/v1/platform/sessions/{}/events", self.session),
            &[("authorization", credential)],
            None,
        )
        .await
    }
}

fn from_control_plane(body: &Value) -> bool {
    body["served_by"] == "control-plane"
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_platform_session_calls_keep_routing_and_announce_deprecation() {
    use everruns_contracts::platform_api::LEGACY_DEPRECATION;
    let s = setup().await;
    let path = format!("/v1/sessions/{}/messages", s.session);
    let response = s.fleet.http.post(format!("{}{path}", s.edge))
        .bearer_auth("user-org-a")
        .json(&json!({ "message": { "role": "user", "content": [{ "type": "text", "text": "legacy" }] } }))
        .send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["deprecation"], LEGACY_DEPRECATION);
    assert!(
        response.headers()["link"]
            .to_str()
            .unwrap()
            .contains(&format!("/v1/platform/sessions/{}/messages", s.session))
    );
    assert_eq!(
        response.json::<Value>().await.unwrap()["status"],
        "accepted"
    );
    for path in [
        format!("/v1/sessions/{}/events", s.session),
        "/v1/commands/list_events".into(),
    ] {
        let request = if path.contains("commands") {
            s.fleet
                .http
                .post(format!("{}{path}", s.edge))
                .json(&json!({"params":{"session_id":s.session}}))
        } else {
            s.fleet.http.get(format!("{}{path}", s.edge))
        };
        let response = request.bearer_auth("user-org-a").send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()["deprecation"], LEGACY_DEPRECATION);
        let value = response.json::<Value>().await.unwrap();
        assert!(!from_control_plane(&value), "{value}");
    }
    // Published Agent Execution URLs are forwarded without migration headers.
    let response = s
        .fleet
        .http
        .get(format!("{}/v1/channels/channel_1/sessions", s.edge))
        .send()
        .await
        .unwrap();
    assert!(!response.headers().contains_key("deprecation"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_v2_orgs_session_calls_reach_the_data_plane_and_records_the_control_plane() {
    let s = setup().await;
    let me = [("authorization", "Bearer user-org-a")];
    let (status, sent) = s
        .call(
            Method::POST,
            &format!("/v1/platform/sessions/{}/messages", s.session),
            &me,
            Some(json!({ "message": { "role": "user", "content": [{ "type": "text", "text": "hi" }] } })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    assert_eq!(sent["status"], "accepted");
    let (status, events) = s.events("Bearer user-org-a").await;
    assert_eq!(status, StatusCode::OK, "{events}");
    assert!(!from_control_plane(&events));
    assert!(events["data"].as_array().is_some_and(|e| !e.is_empty()));

    // The record and everything else: the control plane, with the
    // caller's own credential.
    for path in [
        format!("/v1/sessions/{}", s.session),
        format!("/v1/sessions/{}/pin", s.session),
        "/v1/sessions".to_owned(),
        "/v1/agents".to_owned(),
    ] {
        let (status, body) = s.call(Method::GET, &path, &me, None).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(from_control_plane(&body), "{path}: {body}");
        assert_eq!(body["authorization"], "Bearer user-org-a");
    }
    // A session's files are the data plane's too: a file the session does
    // not have is the data plane's 404, not the control plane's.
    let (status, body) = s
        .call(
            Method::GET,
            &format!("/v1/platform/sessions/{}/fs/notes.md", s.session),
            &me,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!from_control_plane(&body), "{body}");
    assert_eq!(s.cp.exchanges(), 1, "the exchanged token is reused");

    // An org that is not on a data plane, and a session the data plane
    // does not hold: the control plane.
    let (_, body) = s.events("Bearer v1-user").await;
    assert!(from_control_plane(&body), "{body}");
    let other = everruns_contracts::typed_id::SessionId::new();
    let (_, body) = s
        .call(
            Method::GET,
            &format!("/v1/platform/sessions/{other}/events"),
            &me,
            None,
        )
        .await;
    assert!(from_control_plane(&body), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clis_commands_for_a_v2_session_reach_the_data_plane() {
    let s = setup().await;
    let me = [
        ("authorization", "Bearer user-org-a"),
        ("idempotency-key", "send-1"),
    ];
    let send = json!({
        "api_version": "v1",
        "schema_hash": "abc",
        "params": {
            "session_id": s.session,
            "message": { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
        },
    });
    let (status, first) = s
        .call(
            Method::POST,
            "/v1/platform/commands/create_message",
            &me,
            Some(send.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["command"], "create_message");
    assert_eq!(first["schema_hash"], "abc");
    assert_eq!(first["output"]["status"], "accepted", "{first}");
    // A retry with the same key is the same message, admitted once.
    let (_, again) = s
        .call(
            Method::POST,
            "/v1/platform/commands/create_message",
            &me,
            Some(send),
        )
        .await;
    assert_eq!(again["output"]["id"], first["output"]["id"]);

    // Uploaded parts are org records. The control plane must copy them to
    // the shard before admitting the command's message.
    for (index, part) in [
        json!({ "type": "image_file", "image_id": everruns_contracts::typed_id::ImageId::new().to_string() }),
        json!({ "type": "file", "file_id": everruns_contracts::typed_id::FileId::new().to_string() }),
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("upload-{index}");
        let (status, body) = s
            .call(
                Method::POST,
                "/v1/platform/commands/create_message",
                &[
                    ("authorization", "Bearer user-org-a"),
                    ("idempotency-key", &key),
                ],
                Some(json!({ "params": {
                    "session_id": s.session,
                    "message": { "role": "user", "content": [part] },
                } })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(from_control_plane(&body), "{body}");
    }

    let list = json!({ "params": { "session_id": s.session, "limit": 1, "order_desc": true } });
    let (status, listed) = s
        .call(
            Method::POST,
            "/v1/platform/commands/list_events",
            &me,
            Some(list),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed["output"]["data"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    assert!(!from_control_plane(&listed["output"]));

    // Any other command, and one for a session the data plane does not
    // hold, is the control plane's, body and all.
    let other = everruns_contracts::typed_id::SessionId::new();
    for (name, params) in [
        ("create_agent", json!({ "name": "x" })),
        ("list_events", json!({ "session_id": other.to_string() })),
    ] {
        let (_, body) = s
            .call(
                Method::POST,
                &format!("/v1/platform/commands/{name}"),
                &me,
                Some(json!({ "params": params })),
            )
            .await;
        assert!(from_control_plane(&body), "{name}: {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_token_reaches_another_orgs_session() {
    let s = setup().await;
    // A member of another org on the data plane: agentd shows its token
    // no such session, so the call is the control plane's to refuse, as for
    // any session the caller's org does not hold.
    let (_, body) = s.events("Bearer user-org-b").await;
    assert!(from_control_plane(&body), "{body}");
    // An org token sent outright: expired, or signed by someone else.
    let expired =
        s.cp.signer
            .token(ORG, "dp-local", "sessions:write", -120)
            .unwrap();
    // Past its life by more than the clock skew allowed (5 s), but within
    // the 30 s a looser check gave a 30 s token.
    let just_expired =
        s.cp.signer
            .token(ORG, "dp-local", "sessions:write", -10)
            .unwrap();
    let forged = everruns_agentd_testkit::signer::Signer::new("dpk_cp-key-1")
        .unwrap()
        .token(ORG, "dp-local", "admin", 600)
        .unwrap();
    for token in [expired, just_expired, forged] {
        for header in ["authorization", "x-everruns-org-token"] {
            let value = if header == "authorization" {
                format!("Bearer {token}")
            } else {
                token.clone()
            };
            let (status, body) = s
                .call(
                    Method::GET,
                    &format!("/v1/platform/sessions/{}/events", s.session),
                    &[(header, &value)],
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{header}: {body}");
        }
    }
    // A valid one works the same way as an exchanged one.
    let mine = s.cp.org_token(ORG, "sessions:write").unwrap();
    let exchanged = s.cp.exchanges();
    let (status, _) = s
        .call(
            Method::GET,
            &format!("/v1/platform/sessions/{}/events", s.session),
            &[("cookie", &format!("everruns_org_token={mine}"))],
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        s.cp.exchanges(),
        exchanged,
        "nothing exchanged for a token sent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exchanged_token_is_refreshed_before_it_expires() {
    let s = setup().await;
    s.cp.set_token_ttl_secs(4);
    let (status, _) = s.events("Bearer user-org-a").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(s.cp.exchanges(), 1);
    // Halfway through a short life, the next call fetches a fresh one.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let (status, _) = s.events("Bearer user-org-a").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(s.cp.exchanges(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_control_plane_down_a_session_keeps_working() {
    let s = setup().await;
    let (status, _) = s.events("Bearer user-org-a").await;
    assert_eq!(status, StatusCode::OK);
    s.cp.set_down(true);
    let (status, sent) = s
        .call(
            Method::POST,
            &format!("/v1/platform/sessions/{}/messages", s.session),
            &[("authorization", "Bearer user-org-a")],
            Some(json!({ "text": "still here" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    let (status, _) = s.events("Bearer user-org-a").await;
    assert_eq!(status, StatusCode::OK);
    // The control plane's own calls wait for it.
    let (status, _) = s
        .call(
            Method::GET,
            "/v1/agents",
            &[("authorization", "Bearer user-org-a")],
            None,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

/// The load driver against a joined fleet (`agentd-drive load
/// --control-plane`): it signs in as the org with an API key, and one
/// token serves the whole run.
#[tokio::test(flavor = "multi_thread")]
async fn the_load_driver_signs_in_as_an_org_of_the_control_plane() {
    // A fleet without an install, whose nodes take org tokens (an
    // install's nodes take only the fleet's token). The driver runs the
    // host's own agent, so the org needs no namespace.
    let cp = FakeCp::start().await.unwrap();
    cp.set_link_token(LINK);
    cp.set_balance(ORG, 10_000_000);
    let mut link = ControlPlane::new(cp.url.clone());
    link.token = Some(LINK.into());
    link.jwks_url = Some(cp.jwks_url());
    let mut fleet = Fleet::start_with_cp(Some(link)).await;
    fleet.executor(1);
    let drive = |join: bool| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_agentd-drive"));
        command.args([
            "load",
            "--gateways",
            &fleet.bases().join(","),
            "--agent",
            "echo",
            "--sessions",
            "6",
            "--turns",
            "2",
        ]);
        if join {
            command
                .args(["--control-plane", &cp.url, "--org", ORG])
                .env("EVERRUNS_API_KEY", "user-org-a");
        }
        command.output()
    };

    let output = drive(true).await.unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["errors"], 0, "{report}");
    assert_eq!(report["turns_completed"], 12, "{report}");
    assert_eq!(cp.exchanges(), 1, "one token for the whole run");

    // Without a token the joined fleet turns the driver away.
    let output = drive(false).await.unwrap();
    let refused = !output.status.success()
        || serde_json::from_slice::<Value>(&output.stdout)
            .is_ok_and(|report| report["turns_completed"] == 0);
    assert!(refused, "{}", String::from_utf8_lossy(&output.stdout));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_namespace_token_reaches_only_its_sessions_on_an_install_node() {
    let s = setup().await;
    let node = s.fleet.base();
    let get = |path: String, token: String| {
        let http = s.fleet.http.clone();
        let node = node.clone();
        async move {
            http.get(format!("{node}{path}"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    let mine = s.cp.org_token(ORG, "sessions:write").unwrap();
    let session = format!("/v1/sessions/{}", s.session);
    assert_eq!(get(session.clone(), mine.clone()).await, StatusCode::OK);
    // Another namespace's token: no such session.
    let theirs = s.cp.org_token("org-b", "sessions:write").unwrap();
    assert_eq!(get(session.clone(), theirs).await, StatusCode::NOT_FOUND);
    // Nothing but session routes: the rest of a node is the fleet's.
    assert_eq!(
        get("/v1/shards".into(), mine).await,
        StatusCode::UNAUTHORIZED
    );
    // A controller's admin token is no substitute for the fleet token.
    let admin = s.cp.org_token(ORG, "admin").unwrap();
    assert_eq!(get(session, admin).await, StatusCode::UNAUTHORIZED);
}
