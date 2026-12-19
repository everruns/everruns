//! Full wire4/CP custody boundary. Invoked explicitly by the no-build runner.
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use super::{placed, support::Fleet, to_directory};
use base64::Engine as _;
use everruns_agentd::node_control::{ControlPlane, DpKey};
use everruns_agentd::packs::{PackBuilder, PackId};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::{Event, EventContext, InputMessageData};
use reqwest::{Client, Method};
use serde_json::{Value, json};

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
async fn sql(query: String) -> Value {
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new("psql")
            .args(["--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1"])
            .arg("--dbname")
            .arg(std::env::var("AGENTD_CUSTODY_DATABASE_URL").unwrap())
            .env("PGCONNECT_TIMEOUT", "5")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(query.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "fixture SQL failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    })
    .await
    .unwrap()
}
async fn until(what: &str, check: impl AsyncFn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check().await {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
async fn request(http: &Client, method: Method, url: String, body: Option<Value>) -> (u16, Value) {
    let mut call = http.request(method, url).timeout(Duration::from_secs(30));
    if let Some(body) = body {
        call = call.json(&body);
    }
    let response = call.send().await.unwrap();
    let status = response.status().as_u16();
    let body = response.bytes().await.unwrap();
    (
        status,
        if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body)
                .unwrap_or_else(|_| json!({"text":String::from_utf8_lossy(&body)}))
        },
    )
}
async fn cp_post(http: &Client, base: &str, path: &str, body: Value) -> Value {
    let (status, body) = request(
        http,
        Method::POST,
        format!("{base}/api/v1/platform{path}"),
        Some(body),
    )
    .await;
    assert!((200..300).contains(&status), "CP {path}: {status} {body}");
    body
}
fn file_content(value: &Value) -> &str {
    let file = if value["content"].is_null() {
        &value["data"]
    } else {
        value
    };
    file["content"].as_str().expect("file response has content")
}
async fn say(http: &Client, base: &str, session: &str, text: &str) {
    cp_post(
        http,
        base,
        &format!("/sessions/{session}/messages"),
        json!({"message":{"role":"user","content":[{"type":"text","text":text}]}}),
    )
    .await;
}

async fn leader_url(fleet: &Fleet, shard: u32) -> String {
    let leader = fleet.leader(shard).await;
    format!(
        "http://{}",
        fleet
            .addrs(shard)
            .into_iter()
            .find(|(id, _)| *id == leader)
            .unwrap()
            .1
    )
}
async fn image(fleet: &Fleet, session: &str, shard: u32) -> Value {
    let (status, body) = request(
        &fleet.http,
        Method::GET,
        format!(
            "{}/shard/sessions/{session}/image?stub=true",
            leader_url(fleet, shard).await
        ),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["found"], "here", "{body}");
    body["value"].clone()
}

struct Gate(Child);
impl Drop for Gate {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
async fn lock_effect_lane(org: i64) -> Gate {
    tokio::task::spawn_blocking(move || {
        let child=Command::new("psql").args(["--no-psqlrc","-At","-v","ON_ERROR_STOP=1"])
            .arg("--dbname").arg(std::env::var("AGENTD_CUSTODY_DATABASE_URL").unwrap())
            .env("PGCONNECT_TIMEOUT","5").env("PGOPTIONS","-c lock_timeout=5000 -c statement_timeout=10000")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let mut gate=Gate(child);
        writeln!(gate.0.stdin.as_mut().unwrap(),"BEGIN; SELECT scope FROM dp_feed_inbox_lanes WHERE scope='org:{org}' AND post FOR UPDATE;\n\\echo CUSTODY_LOCKED").unwrap();
        gate.0.stdin.as_mut().unwrap().flush().unwrap();
        let mut output=BufReader::new(gate.0.stdout.take().unwrap());let mut saw_scope=false;
        loop {let mut line=String::new();assert!(output.read_line(&mut line).unwrap()>0,"effect lock subprocess exited");
            if line.trim()==format!("org:{org}"){saw_scope=true;}
            if line.trim()=="CUSTODY_LOCKED"{break;}
        }
        assert!(saw_scope,"the existing effect lane was not locked");gate
    }).await.unwrap()
}
fn copy_private_tree(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for item in std::fs::read_dir(source).unwrap() {
        let item = item.unwrap();
        let ty = item.file_type().unwrap();
        if ty.is_dir() {
            copy_private_tree(&item.path(), &target.join(item.file_name()));
        } else if ty.is_file() {
            std::fs::copy(item.path(), target.join(item.file_name())).unwrap();
        }
    }
}
struct Stack {
    server: Child,
    fleet: Option<Fleet>,
    evidence: PathBuf,
}
impl Drop for Stack {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        if let Some(mut fleet) = self.fleet.take() {
            fleet.kill_executor(1);
            for shard in [0, 1] {
                for (node, _) in fleet.addrs(shard) {
                    fleet.kill_node(shard, node);
                }
            }
            // Synthetic fixture data only; output is a fresh private directory.
            // CI uploads the report/logs, not these sealed/WAL bodies.
            copy_private_tree(fleet.data_path(), &self.evidence.join("fleet-data"));
            drop(fleet);
        }
    }
}
fn checkpoint(evidence: &Path, step: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(evidence.join("steps.jsonl"))
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"step":step,"at":chrono::Utc::now().to_rfc3339()})
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the built CP server and a fresh disposable PostgreSQL database; run prove_cp_history_custody.py"]
async fn real_cp_history_custody_survives_lifecycle() {
    let evidence = PathBuf::from(
        std::env::var("AGENTD_CUSTODY_EVIDENCE").expect("use the qualification runner"),
    );
    let database = std::env::var("AGENTD_CUSTODY_DATABASE_URL").unwrap();
    assert!(
        database.contains("/agentd_custody_"),
        "refuse any non-disposable database"
    );
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    let base = format!("http://{address}");
    let token = uuid::Uuid::new_v4().simple().to_string();
    let key = rand::random::<[u8; 32]>();
    let mut cp = ControlPlane::new(format!("{base}/api"));
    cp.data_plane = "custody-e2e".into();
    cp.token = Some(token.clone());
    cp.dp_key = Some(DpKey(key));
    cp.jwks_url = None;
    // The control plane drives agentd only through the public namespace
    // API (`PUT /v1/namespaces/{org}`, `POST .../sessions`), which a node
    // serves only when it runs an install, as production does
    // (`AGENTD_INSTALL`, `node --install`).
    let mut fleet = Fleet::start_with_install(Some(cp)).await;
    // This executor runs the CP-created provider connection, whose empty
    // LlmSim key is still sealed with this fixture's plane key.
    fleet.executor(1).set_dp_key(key);
    for shard in [0, 1] {
        for version in [2, 3, 4] {
            let (status, value) = request(
                &fleet.http,
                Method::POST,
                format!(
                    "{}/shard/protocol/finalize",
                    leader_url(&fleet, shard).await
                ),
                Some(json!({"version":version})),
            )
            .await;
            assert_eq!(status, 200, "{value}");
        }
    }
    let gateway = leader_url(&fleet, 0).await;
    let log = std::fs::File::create(evidence.join("server.log")).unwrap();
    let secret = base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; 32]>());
    let mut command = Command::new(std::env::var("AGENTD_CUSTODY_SERVER_BIN").unwrap());
    command.env_clear().current_dir(&evidence);
    for name in [
        "PATH",
        "LD_LIBRARY_PATH",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "TMPDIR",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("DATABASE_URL", database)
        .env("HTTP_ADDR", address.to_string())
        .env("AUTH_MODE", "none")
        // Controller service definitions use the configured API origin.
        .env("AUTH_BASE_URL", format!("{base}/api"))
        // Rollout overrides take grades; enable observer effects in this dev fixture.
        .env("FEATURE_OBSERVERS", "dev")
        .env("DEPLOYMENT_GRADE", "dev")
        .env("SECRETS_ENCRYPTION_KEY", format!("kek-v1:{secret}"))
        .env("RATE_LIMIT_API_REQUESTS_PER_MINUTE", "0")
        .env("EVERRUNS_DEFAULT_DATA_PLANE", "custody-e2e")
        .env("EVERRUNS_DEFAULT_DATA_PLANE_URL", &gateway)
        .env("EVERRUNS_DP_TOKEN", &token)
        .env(
            "EVERRUNS_DP_KEY",
            base64::engine::general_purpose::STANDARD.encode(key),
        )
        .env_remove("STORAGE_BLOB_BACKEND")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    drop(reserved);
    let server = command.spawn().unwrap();
    let mut stack = Stack {
        server,
        fleet: Some(fleet),
        evidence: evidence.clone(),
    };
    let fleet = stack.fleet.as_mut().unwrap();
    let http = Client::builder().no_proxy().build().unwrap();
    until("CP readiness", async || {
        http.get(format!("{base}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    })
    .await;
    until("default org placement", async || {
        sql("SELECT to_json(count(*)) FROM dp_orgs WHERE data_plane_id='custody-e2e'".into())
            .await
            .as_i64()
            .is_some_and(|n| n > 0)
    })
    .await;
    let provider = cp_post(
        &http,
        &base,
        "/providers",
        json!({"name":"custody-e2e","provider_type":"llmsim"}),
    )
    .await;
    let model = cp_post(
        &http,
        &base,
        &format!("/providers/{}/models", provider["id"].as_str().unwrap()),
        json!({"model_id":"custody","display_name":"Custody simulator","enabled":true}),
    )
    .await;
    let harness = cp_post(
        &http,
        &base,
        "/harnesses",
        json!({"name":"custody-e2e","display_name":"Custody qualification","system_prompt":""}),
    )
    .await;
    let agent=cp_post(&http,&base,"/agents",json!({"name":"custody-e2e","display_name":"Custody qualification","system_prompt":"Answer.","harness_id":harness["id"],"default_model_id":model["id"]})).await;
    let observer=cp_post(&http,&base,"/observers",json!({"name":"custody-e2e","sampling_rate":1.0,"scorers":[{"key":"original-turn","scope":"turn","method":"rule","rule":{"type":"contains","text":"done","weight":1.0}}]})).await;
    let created = cp_post(
        &http,
        &base,
        "/sessions",
        json!({"agent_id":agent["id"],"title":"Custody lifecycle"}),
    )
    .await;
    let session = created["id"].as_str().unwrap().to_owned();
    let typed: SessionId = session.parse().unwrap();
    let owner = sql(format!(
        "SELECT to_json(org_id) FROM sessions WHERE id={}",
        quoted(&typed.uuid().to_string())
    ))
    .await
    .as_i64()
    .unwrap();
    let org = format!("org_{owner:032x}");
    until("observer event tap delivered", async || {
        let (status, body) = request(
            &fleet.http,
            Method::GET,
            format!("{gateway}/shard/orgs/{org}/full"),
            None,
        )
        .await;
        status == 200
            && body["policy"]["events"]
                .as_array()
                .is_some_and(|types| types.iter().any(|kind| kind == "turn.completed"))
    })
    .await;
    // Desired policy receipt is not applied tap readiness: the tenants poll
    // commits a separate Taps command on each shard. Observe every replica.
    let taps_path = format!("/shard/orgs/{org}/taps");
    for bearer in [None, Some("wrong-custody-fleet-token")] {
        let mut call = http.get(format!("{gateway}{taps_path}"));
        if let Some(bearer) = bearer {
            call = call.bearer_auth(bearer);
        }
        assert_eq!(call.send().await.unwrap().status().as_u16(), 401);
    }
    until(
        "observer tap types applied by every actual replica",
        async || {
            for shard in [0, 1] {
                for (node, address) in fleet.addrs(shard) {
                    let (status, body) = request(
                        &fleet.http,
                        Method::GET,
                        format!("http://{address}{taps_path}"),
                        None,
                    )
                    .await;
                    if status != 200
                        || body["shard"] != shard
                        || body["node"] != node
                        || !body["applied"].is_u64()
                        || !body["types"].as_array().is_some_and(|types| {
                            ["turn.completed", "tool.completed", "session.idled"]
                                .iter()
                                .all(|wanted| {
                                    types.iter().any(|kind| kind.as_str() == Some(*wanted))
                                })
                        })
                    {
                        return false;
                    }
                }
            }
            true
        },
    )
    .await;
    say(&http, &base, &session, "baseline").await;
    fleet.turns(&session, 1).await;
    let _ = fleet
        .post(
            &format!("/v1/sessions/{session}/fs/proof.txt"),
            json!({"content":"baseline","encoding":"utf8"}),
        )
        .await;
    // An empty inbox before its first delivery is vacuous. Require the actual
    // baseline listener receipt before locking its already-created post lane.
    until("baseline completed event", async || {
        let events = fleet.events(&session).await;
        std::fs::write(
            evidence.join("baseline-events.json"),
            serde_json::to_vec_pretty(&events).unwrap(),
        )
        .unwrap();
        let view = fleet.get(&format!("/v1/sessions/{session}")).await;
        std::fs::write(
            evidence.join("baseline-view.json"),
            serde_json::to_vec_pretty(&view).unwrap(),
        )
        .unwrap();
        assert!(
            !events.iter().any(|event| event["type"] == "turn.failed"),
            "baseline turn failed; see retained baseline-events.json"
        );
        events.iter().any(|event| event["type"] == "turn.completed")
    })
    .await;
    let baseline_turn = fleet
        .events(&session)
        .await
        .into_iter()
        .rev()
        .find(|event| event["type"] == "turn.completed")
        .unwrap()["data"]["turn_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let baseline_score = format!(
        "SELECT to_json(count(*)) FROM trace_scores s JOIN observers o ON o.id=s.observer_id WHERE o.public_id={} AND s.turn_id={}",
        quoted(observer["id"].as_str().unwrap()),
        quoted(&baseline_turn)
    );
    until("baseline listener receipt", async || {
        sql(baseline_score.clone()).await == json!(1)
    })
    .await;
    until("warm effects complete", async || {
        sql(format!(
            "SELECT to_json(count(*)) FROM dp_feed_inbox WHERE org_id={owner}"
        ))
        .await
            == json!(0)
    })
    .await;
    let original_shard = placed(fleet, &session).await["shard"].as_u64().unwrap() as u32;
    let baseline = image(fleet, &session, original_shard).await;
    assert_eq!(
        file_content(
            &fleet
                .get(&format!("/v1/sessions/{session}/fs/proof.txt"))
                .await
        ),
        "baseline"
    );

    let gate = lock_effect_lane(owner).await;
    checkpoint(&evidence, "real-post-lane-row-locked");
    let started = Instant::now();
    say(&http, &base, &session, "original-before-revert").await;
    fleet.turns(&session, 2).await;
    let (status, read) = request(
        &http,
        Method::GET,
        format!("{base}/api/v1/platform/sessions/{session}/events"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{read}");
    assert!(
        read.to_string().contains("original-before-revert"),
        "CP read did not reach DP events"
    );
    let (status, changed) = request(
        &fleet.http,
        Method::PUT,
        format!("{gateway}/v1/sessions/{session}/fs/proof.txt"),
        Some(json!({"content":"changed-before-revert","encoding":"utf8"})),
    )
    .await;
    assert_eq!(status, 200, "{changed}");
    let original = fleet
        .events(&session)
        .await
        .into_iter()
        .rev()
        .find(|e| e["type"] == "turn.completed")
        .unwrap();
    let event_id = original["id"].as_str().unwrap().to_owned();
    let turn_id = original["data"]["turn_id"].as_str().unwrap().to_owned();
    let sequence = original["sequence"].as_i64().unwrap();
    let record_query = format!(
        "SELECT COALESCE(json_agg(r),'[]') FROM(SELECT source,incarnation,record_index,record_ordinal,shard,body,core_done,completed FROM dp_feed_inbox WHERE org_id={owner} AND body->>'type'='Events' AND body->>'session_id'={} AND (body->>'from')::int<={sequence} AND(body->>'to')::int>={sequence})r",
        quoted(&session)
    );
    until("immutable custody and core receipt", async || {
        let rows = sql(record_query.clone()).await;
        rows.as_array().is_some_and(|rows| {
            rows.iter().any(|r| {
                r["core_done"] == true && r["body"]["custody"]["manifest_sha256"].is_string()
            })
        })
    })
    .await;
    let row = sql(record_query)
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["core_done"] == true)
        .unwrap()
        .clone();
    assert_eq!(row["completed"], false);
    until(
        "source feed released while effects stay locked",
        async || {
            let (_, inspect) = request(
                &fleet.http,
                Method::GET,
                format!("{}/shard/inspect", leader_url(fleet, original_shard).await),
                None,
            )
            .await;
            inspect["feed_pending"] == 0
        },
    )
    .await;
    let ack_ms = started.elapsed().as_millis();
    assert!(
        ack_ms < 5000,
        "fast Ack took {ack_ms}ms while post lane stayed locked"
    );
    let score_query = format!(
        "SELECT to_json(count(*)) FROM trace_scores s JOIN observers o ON o.id=s.observer_id WHERE o.public_id={} AND s.turn_id={}",
        quoted(observer["id"].as_str().unwrap()),
        quoted(&turn_id)
    );
    assert_eq!(
        sql(score_query.clone()).await,
        json!(0),
        "effect ran under the held lane lock"
    );
    checkpoint(&evidence, "fast-ack-original-position-before-effects");
    let target = 1 - original_shard;
    let moved = fleet
        .post(
            &format!("/v1/sessions/{session}/move"),
            json!({"shard":target}),
        )
        .await;
    assert_eq!(moved["moved"], true, "{moved}");
    until("moved source feed drained before restore", async || {
        let (_, view) = request(
            &fleet.http,
            Method::GET,
            format!("{}/shard/inspect", leader_url(fleet, target).await),
            None,
        )
        .await;
        view["feed_pending"] == 0
    })
    .await;
    let current = image(fleet, &session, target).await;
    let inspect = request(
        &fleet.http,
        Method::GET,
        format!("{}/shard/inspect", leader_url(fleet, target).await),
        None,
    )
    .await
    .1;
    let branch = everruns_agentd::state::new_branch(chrono::Utc::now().timestamp_millis());
    assert_eq!(fleet.propose(target,json!({"op":"revert_prepare","session":session,"incarnation":inspect["incarnation"].as_u64().unwrap().max(1),"generation":current["generation"],"current_branch":current["branch"].as_u64().unwrap_or(0),"expected_pending":null,"branch":branch})).await["result"],"ok");
    assert_eq!(
        fleet
            .propose(
                target,
                json!({"op":"revert","session":session,"image":baseline,"branch":branch,"now_ms":0})
            )
            .await["result"],
        "ok"
    );
    assert_eq!(
        file_content(
            &fleet
                .get(&format!("/v1/sessions/{session}/fs/proof.txt"))
                .await
        ),
        "baseline"
    );
    say(&http, &base, &session, "new-branch-at-reused-sequences").await;
    fleet.turns(&session, 2).await;
    let new_events = fleet.events(&session).await;
    assert!(!new_events.iter().any(|e| e["id"] == event_id));
    assert!(
        new_events
            .iter()
            .any(|e| e["sequence"] == sequence && e["id"] != event_id)
    );
    checkpoint(&evidence, "moved-and-reverted-with-real-sequence-reuse");
    let query = format!(
        "feed_source={}&feed_incarnation={}&feed_index={}&feed_ordinal={}&history_branch={}&custody_sha256={}&from={}&to={}&types={}&paged=1",
        row["shard"].as_str().unwrap(),
        row["incarnation"],
        row["record_index"],
        row["record_ordinal"],
        row["body"]["history_branch"],
        row["body"]["custody"]["manifest_sha256"].as_str().unwrap(),
        row["body"]["from"],
        row["body"]["to"],
        row["body"]["types"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>()
            .join(",")
    );
    let private = format!("{gateway}/dp/v1/orgs/{org}/sessions/{session}/feed-events?{query}");
    let org_token = cp_post(&http, &base, "/auth/token", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    for credential in [None, Some("wrong-fleet-token".to_owned()), Some(org_token)] {
        let mut call = http.get(&private);
        if let Some(token) = credential {
            call = call.bearer_auth(token);
        }
        assert_eq!(call.send().await.unwrap().status().as_u16(), 401);
    }
    let wrong_org = private.replace(
        &format!("/orgs/{org}/"),
        "/orgs/org_ffffffffffffffffffffffffffffffff/",
    );
    assert_eq!(
        request(&fleet.http, Method::GET, wrong_org, None).await.0,
        404
    );
    let digest = row["body"]["custody"]["manifest_sha256"].as_str().unwrap();
    assert!(
        !(200..300).contains(
            &request(
                &fleet.http,
                Method::GET,
                private.replace(digest, &"f".repeat(64)),
                None
            )
            .await
            .0
        ),
        "bad ref fell back to current live events"
    );
    assert_eq!(
        to_directory(
            fleet,
            &session,
            json!({"op":"delete_directory","session":session})
        )
        .await["result"],
        "ok"
    );
    for shard in [0, 1] {
        until("retryable private deletion completed", async || {
            let (status, value) = request(
                &fleet.http,
                Method::POST,
                format!(
                    "{}/shard/sessions/{session}/delete",
                    leader_url(fleet, shard).await
                ),
                Some(json!({})),
            )
            .await;
            assert!(
                status == 200 || status == 503,
                "delete failed: {status} {value}"
            );
            status == 200 && value == true
        })
        .await;
    }
    assert_eq!(
        request(
            &fleet.http,
            Method::GET,
            format!("{gateway}/v1/sessions/{session}"),
            None
        )
        .await
        .0,
        404
    );
    let orphan_id = SessionId::new();
    let mut orphan_event = Event::new(
        orphan_id,
        EventContext::empty(),
        InputMessageData::new(everruns_core::RuntimeMessage::user(
            "unreferenced GC control",
        )),
    );
    orphan_event.sequence = Some(1);
    let mut pack = PackBuilder::new(PackId::new(0, 1, 999));
    let orphan = pack.add(&[orphan_event], 0).unwrap();
    fleet.store().put_pack(pack).await.unwrap();
    let swept = fleet
        .store()
        .sweep_packs(
            Duration::ZERO,
            chrono::Utc::now().timestamp_millis() + 365 * 24 * 60 * 60 * 1000i64,
        )
        .await
        .unwrap();
    assert!(
        swept.skipped.is_none() && swept.deleted >= 1,
        "actual GC did not collect its orphan control"
    );
    assert!(
        fleet
            .store()
            .load(orphan_id, &[orphan], 1, 1)
            .await
            .is_err()
    );
    let (status, page) = request(&fleet.http, Method::GET, private.clone(), None).await;
    assert_eq!(status, 200, "{page}");
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == event_id)
    );
    checkpoint(
        &evidence,
        "deleted-authority-and-collected-orphan-original-escrow-still-readable",
    );
    drop(gate);
    until("deferred original listener matched", async || {
        sql(score_query.clone()).await == json!(1)
    })
    .await;
    let job_query = format!(
        "SELECT to_json(count(*)) FROM dp_feed_inbox WHERE source={} AND incarnation={} AND record_index={} AND record_ordinal={}",
        quoted(row["source"].as_str().unwrap()),
        row["incarnation"],
        row["record_index"],
        row["record_ordinal"]
    );
    until("original effects receipt completed", async || {
        sql(job_query.clone()).await == json!(0)
    })
    .await;
    let replay = json!({"data_plane":"custody-e2e","source":row["shard"],"incarnation":row["incarnation"],"records":[row["body"].clone()]});
    let (status, _) = request(
        &fleet.http,
        Method::POST,
        format!("{base}/api/dp/v1/feed"),
        Some(replay),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        sql(score_query).await,
        json!(1),
        "source retry duplicated completed listener matching"
    );
    checkpoint(
        &evidence,
        "released-real-effect-lock-original-listener-and-receipt-completed",
    );
    // A genuinely legacy pointer is admitted durably but cannot release its
    // source prefix before the real effect lane completes its paged reads.
    let second = cp_post(
        &http,
        &base,
        "/sessions",
        json!({"agent_id":agent["id"],"title":"Legacy custody"}),
    )
    .await;
    let second = second["id"].as_str().unwrap().to_owned();
    say(&http, &base, &second, "legacy-live-history").await;
    fleet.turns(&second, 1).await;
    until("new session warm effects complete", async || {
        sql(format!(
            "SELECT to_json(count(*)) FROM dp_feed_inbox WHERE org_id={owner}"
        ))
        .await
            == json!(0)
    })
    .await;
    let event = fleet
        .events(&second)
        .await
        .into_iter()
        .find(|event| event["type"] == "turn.completed")
        .unwrap();
    let legacy = json!({"data_plane":"custody-e2e","source":"legacy-custody-source","incarnation":1,"records":[{
        "index":1,"ordinal":0,"org_id":org,"at_unix_ms":chrono::Utc::now().timestamp_millis(),
        "type":"Events","session_id":second,"from":event["sequence"],"to":event["sequence"],"types":["turn.completed"]
    }]});
    let legacy_gate = lock_effect_lane(owner).await;
    let (status, ack) = request(
        &fleet.http,
        Method::POST,
        format!("{base}/api/dp/v1/feed"),
        Some(legacy.clone()),
    )
    .await;
    assert_eq!(status, 200, "{ack}");
    assert_eq!(
        ack["stored_through"],
        json!([0, 0]),
        "legacy mutable history was acknowledged before its effects"
    );
    let legacy_query = format!(
        "SELECT COALESCE(json_agg(r),'[]') FROM(SELECT ack_blocking,completed FROM dp_feed_inbox WHERE org_id={owner} AND shard='legacy-custody-source')r"
    );
    assert_eq!(sql(legacy_query.clone()).await[0]["ack_blocking"], true);
    drop(legacy_gate);
    until(
        "legacy paged effects retained as completed receipt",
        async || sql(legacy_query.clone()).await[0]["completed"] == true,
    )
    .await;
    let (status, ack) = request(
        &fleet.http,
        Method::POST,
        format!("{base}/api/dp/v1/feed"),
        Some(legacy),
    )
    .await;
    assert_eq!(status, 200, "{ack}");
    assert_eq!(ack["stored_through"], json!([1, 0]));
    assert_eq!(sql(legacy_query).await, json!([]));
    checkpoint(
        &evidence,
        "legacy-source-prefix-held-until-real-effects-complete",
    );

    // A real node replaying immutable archives refuses an old CP capability
    // boundary before any Events POST. The old peer fixture is only this
    // negative compatibility endpoint; all positive work used the real CP.
    let event_posts = Arc::new(AtomicUsize::new(0));
    let observed = event_posts.clone();
    let old=axum::Router::new().route("/dp/v1/capabilities",axum::routing::get(||async{axum::Json(json!({"features":[]}))}))
        .route("/dp/v1/feed",axum::routing::post(move|axum::Json(batch):axum::Json<Value>|{let observed=observed.clone();async move{
            if batch["records"].as_array().unwrap().iter().any(|record|record["type"]=="Events"){observed.fetch_add(1,Ordering::SeqCst);}
            axum::Json(json!({"source":batch["source"],"incarnation":batch["incarnation"],"stored_through":[0,0]}))
        }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let old_url = format!("http://{}", listener.local_addr().unwrap());
    let old_task = tokio::spawn(async move {
        axum::serve(listener, old).await.unwrap();
    });
    let leader = fleet.leader(0).await;
    let follower = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node != leader)
        .unwrap();
    fleet.restart_with(0, follower.0, |cfg| {
        cfg.control_plane.as_mut().unwrap().url = old_url.clone()
    });
    let follower_url = format!("http://{}", follower.1);
    until("old-peer node restarted", async || {
        http.get(format!("{follower_url}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    })
    .await;
    let(status,refused)=request(&fleet.http,Method::POST,format!("{follower_url}/dp/v1/feed/replay"),Some(json!({"command_id":"custody-negative-replay","source":row["shard"],"incarnation":row["incarnation"],"from_index":row["record_index"]}))).await;
    assert_eq!(status, 502, "{refused}");
    assert!(
        refused.to_string().contains("feed.event_escrow"),
        "replay did not identify the immutable reader upgrade"
    );
    assert_eq!(
        event_posts.load(Ordering::SeqCst),
        0,
        "immutable history was downgraded to old mutable replay"
    );
    old_task.abort();
    checkpoint(
        &evidence,
        "old-peer-replay-upgrade-boundary-refused-before-event-send",
    );

    std::fs::write(evidence.join("report.json"),serde_json::to_vec_pretty(&json!({"ok":true,"executed_cases":1,"fast_ack_ms":ack_ms,"session":session,"original_event_id":event_id,"original_turn_id":turn_id,"reused_sequence":sequence,"original_source":row["shard"],"incarnation":row["incarnation"],"index":row["record_index"],"ordinal":row["record_ordinal"],"gc_deleted":swept.deleted,"deferred_listener_rows":1,"legacy_prefix_guard":true,"old_peer_event_posts":0})).unwrap()).unwrap();
}

#[path = "runtime_capabilities.rs"]
mod runtime_capabilities;
