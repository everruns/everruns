//! A real install composes DP and consumer discovery without duplicate routes.
use super::*;
use everruns_contracts::dataplane as dp;
use reqwest::Method;

#[tokio::test(flavor = "multi_thread")]
async fn standalone_discovery_keeps_link_auth_and_negotiates_implemented_protocol_four_flows() {
    const KEY: &str = "0123456789abcdef0123456789";
    let data = tempfile::tempdir().unwrap();
    let auth = Auth::default().with_keys(&format!("owner:{KEY}")).unwrap();
    // Actual listener/bootstrap composition is the regression boundary: the
    // duplicate GET previously panicked before start could return.
    let served = start(
        config(data.path(), false, auth),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    let public = Client::new(&served, Some(KEY));
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let token = std::fs::read_to_string(data.path().join("fleet.token")).unwrap();
    let fleet = Client {
        base: format!("http://{}", internal.trim()),
        key: Some(token.trim().into()),
        http: reqwest::Client::new(),
    };
    for key in [None, Some(KEY.to_owned())] {
        let unauthorized = Client {
            base: fleet.base.clone(),
            key,
            http: reqwest::Client::new(),
        };
        for path in ["/dp/v1/capabilities", dp::FEED_MUTABLE_PATH] {
            assert_eq!(unauthorized.call(Method::GET, path, None).await.0, 401);
        }
        assert_eq!(
            unauthorized
                .call(Method::POST, "/dp/v1/feed/health", Some(json!({})))
                .await
                .0,
            401
        );
    }
    // Public API authentication does not substitute for the private link token.
    assert_eq!(
        public
            .call(Method::GET, "/dp/v1/capabilities", None)
            .await
            .0,
        401
    );
    let (status, value) = fleet.call(Method::GET, "/dp/v1/capabilities", None).await;
    assert_eq!(status, 200, "{value}");
    let discovery: dp::LinkCapabilities = serde_json::from_value(value).unwrap();
    for feature in [
        dp::SESSION_STORAGE_BATCH,
        dp::FEED_EVENTS,
        dp::FEED_INGEST,
        dp::FEED_EVENT_ESCROW,
        dp::FEED_MUTABLE_RECOVERY,
        dp::SPEND_ALLOWANCES,
    ] {
        assert!(discovery.supports(feature), "{feature}");
    }
    assert!(discovery.supports(dp::FEED_HEALTH_PARTS));
    let (status, value) = fleet.call(Method::GET, dp::FEED_MUTABLE_PATH, None).await;
    assert_eq!(status, 200, "{value}");
    let mutable: dp::LinkCapabilities = serde_json::from_value(value).unwrap();
    assert!(mutable.supports(dp::FEED_MUTABLE));
    assert!(mutable.supports(dp::FEED_MUTABLE_RECOVERY));
    assert!(mutable.supports(dp::FEED_HEALTH_PARTS));
    for path in ["/dp/v1/feed", dp::FEED_MUTABLE_PATH] {
        let (status, ack) = fleet
            .call(
                Method::POST,
                path,
                Some(
                    json!({"data_plane":"agentd","source":"shard-0","incarnation":1,"records":[]}),
                ),
            )
            .await;
        assert_eq!(status, 200, "{ack}");
        assert_eq!(ack["stored_through"], json!([0, 0]));
    }
    for version in 2..=4 {
        public
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({"version":version}),
            )
            .await;
    }
    public
        .ready(
            Method::PUT,
            "/v1/agents/plain",
            json!({"name":"plain","instructions":"Answer.","model":{"provider":"p","model":"m"}}),
        )
        .await;
    let created = public
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({"agent_id":"plain","labels":{"org":"discovery"}}),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    let (status, patched) = public
        .call(
            Method::PATCH,
            &format!("/v1/sessions/{session}"),
            Some(json!({"expected_revision":0,"title":"after discovery"})),
        )
        .await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["title"], "after discovery");
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_large_health_finalization_requires_its_durable_exact_archive() {
    use futures::StreamExt;
    let data = tempfile::tempdir().unwrap();
    let served = start(
        config(data.path(), true, Auth::open()),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let token = std::fs::read_to_string(data.path().join("fleet.token")).unwrap();
    let fleet = Client {
        base: format!("http://{}", internal.trim()),
        key: Some(token.trim().into()),
        http: reqwest::Client::new(),
    };
    let orgs: Vec<dp::OrgHealth> = (0..5121)
        .map(|index| dp::OrgHealth {
            org_id: format!("org-{index}-{}", "x".repeat(900)),
            sessions: 1,
            ..Default::default()
        })
        .collect();
    let record: dp::FeedRecord = serde_json::from_value(json!({
        "index":900,"ordinal":0,"org_id":"","at_unix_ms":1,
        "type":"Health","sessions":5121,"running_turns":0,"lag_ms":0,"orgs":orgs
    }))
    .unwrap();
    assert!(serde_json::to_vec(&record).unwrap().len() > 4 << 20);
    let mut digest = dp::HealthPopulationDigest::new();
    if let dp::Record::Health { orgs, .. } = &record.record {
        for org in orgs {
            digest.push(org);
        }
    }
    let mut header = record.clone();
    if let dp::Record::Health { orgs, .. } = &mut header.record {
        orgs.clear();
    }
    let finalize = dp::FeedHealthPart {
        data_plane: "agentd".into(),
        source: "shard-0".into(),
        incarnation: 1,
        record: header,
        org_count: 5121,
        population_sha256: digest.finish(),
        part_index: None,
        part_sha256: None,
    };
    let send = |part: &dp::FeedHealthPart| serde_json::to_value(part).unwrap();
    // A syntactically valid finalize cannot discard the Raft source before its
    // population has reached the durable archive, even with the link token.
    let (status, response) = fleet
        .call(Method::POST, "/dp/v1/feed/health", Some(send(&finalize)))
        .await;
    assert_eq!(status, 409, "{response}");
    let store = served.install.store.as_ref().unwrap();
    store.put_feed("shard-0", 1, &[record]).await.unwrap();
    let reference = store
        .health_archive_reference("shard-0", 1, (900, 0))
        .await
        .unwrap();
    let mut parts = store.stream_health_parts(reference).await;
    let mut count = 0;
    while let Some(part) = parts.next().await {
        let part = part.unwrap();
        let mut request = finalize.clone();
        request.part_index = Some(part.part_index);
        request.part_sha256 = Some(part.orgs_sha256);
        if let dp::Record::Health { orgs, .. } = &mut request.record.record {
            *orgs = part.orgs;
        }
        let mut invalid = request.clone();
        invalid.part_sha256 = Some("0".repeat(64));
        let (status, value) = fleet
            .call(Method::POST, "/dp/v1/feed/health", Some(send(&invalid)))
            .await;
        assert_eq!(status, 400, "{value}");
        let (status, value) = fleet
            .call(Method::POST, "/dp/v1/feed/health", Some(send(&request)))
            .await;
        assert_eq!(status, 200, "{value}");
        let ack: dp::FeedHealthPartAck = serde_json::from_value(value).unwrap();
        assert!(!ack.complete);
        assert_eq!(ack.stored_part, None);
        assert!(ack.feed.stored_through < (900, 0));
        assert_eq!(ack.next_part, request.part_index.unwrap() + 1);
        count += 1;
    }
    assert_eq!(count, 6);
    let mut wrong_header = finalize.clone();
    wrong_header.record.at_unix_ms += 1;
    let (status, value) = fleet
        .call(
            Method::POST,
            "/dp/v1/feed/health",
            Some(send(&wrong_header)),
        )
        .await;
    assert_eq!(status, 409, "{value}");
    let mut wrong = finalize.clone();
    wrong.population_sha256 = "0".repeat(64);
    let (status, value) = fleet
        .call(Method::POST, "/dp/v1/feed/health", Some(send(&wrong)))
        .await;
    assert_eq!(status, 409, "{value}");
    for _ in 0..2 {
        let (status, value) = fleet
            .call(Method::POST, "/dp/v1/feed/health", Some(send(&finalize)))
            .await;
        assert_eq!(status, 200, "{value}");
        let ack: dp::FeedHealthPartAck = serde_json::from_value(value).unwrap();
        assert!(ack.complete);
        assert_eq!(ack.feed.stored_through, (900, 0));
        assert_eq!(ack.next_part, 6);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_health_intake_rejects_excess_bodies_and_recovers_after_disconnect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let data = tempfile::tempdir().unwrap();
    let served = start(
        config(data.path(), true, Auth::open()),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let token = std::fs::read_to_string(data.path().join("fleet.token")).unwrap();
    let url = format!("http://{}/dp/v1/feed/health", internal.trim());
    let http = reqwest::Client::new();
    let malformed = http
        .post(&url)
        .bearer_auth(token.trim())
        .header("content-type", "application/json")
        .body("{")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), 400);
    let oversized = http
        .post(&url)
        .bearer_auth(token.trim())
        .header("content-type", "application/json")
        .body(vec![b' '; dp::FEED_HEALTH_MAX_BYTES + 1])
        .send()
        .await
        .unwrap();
    assert_eq!(oversized.status(), 413);
    let mut held = Vec::new();
    for _ in 0..4 {
        let mut socket = tokio::net::TcpStream::connect(internal.trim())
            .await
            .unwrap();
        socket.write_all(format!(
            "POST /dp/v1/feed/health HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: 1024\r\nExpect: 100-continue\r\n\r\n", internal.trim(), token.trim()
        ).as_bytes()).await.unwrap();
        // Hyper sends Continue only once the authenticated handler polls the
        // body. This observes actual admission without a test-only gate.
        let response = tokio::time::timeout(Duration::from_secs(5), async {
            let mut response = Vec::new();
            while !response.ends_with(b"\r\n\r\n") && response.len() < 1024 {
                response.push(socket.read_u8().await.unwrap());
            }
            response
        })
        .await
        .unwrap();
        assert!(
            String::from_utf8_lossy(&response).starts_with("HTTP/1.1 100"),
            "{response:?}"
        );
        held.push(socket);
    }
    let rejected = tokio::time::timeout(
        Duration::from_secs(2),
        http.post(&url)
            .bearer_auth(token.trim())
            .header("content-type", "application/json")
            .body("{")
            .send(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(rejected.status(), 503);
    // A separate listener remains responsive while every Health body is held.
    assert!(
        http.get(format!("http://{}/health", served.addr))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    drop(held);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = http
                .post(&url)
                .bearer_auth(token.trim())
                .header("content-type", "application/json")
                .body("{")
                .send()
                .await
                .unwrap();
            if response.status() == 400 {
                break;
            }
            assert_eq!(response.status(), 503);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
