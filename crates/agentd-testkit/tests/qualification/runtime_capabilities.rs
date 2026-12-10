//! Actual CP process + private PostgreSQL + real Raft/executor flows.
//! CP, transport and executor are real; LLM and Slack provider responses are simulated.
#[path = "runtime_slack.rs"]
mod runtime_slack;
use super::*;
use everruns_contracts::runtime::capability_catalog::CapabilityCatalog;
async fn completed(fleet: &Fleet, session: &str, turns: u64, needle: &str) {
    fleet.turns(session, turns).await;
    let events = fleet.events(session).await;
    assert!(
        !events.iter().any(|e| e["type"] == "turn.failed"),
        "{events:#?}"
    );
    assert!(
        events
            .iter()
            .filter(|e| e["type"] == "tool.completed")
            .any(|e| e["data"]["success"] == true && e.to_string().contains(needle)),
        "missing {needle}: {events:#?}"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the built CP and an owned fresh database; use prove_cp_history_custody.py --case runtime5"]
async fn real_cp_runtime5_injection_and_external_maintenance() {
    everruns_agentd::cli::init_tracing();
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
    let grpc_reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let grpc_address = grpc_reserved.local_addr().unwrap();
    let base = format!("http://{address}");
    let token = uuid::Uuid::new_v4().simple().to_string();
    let key = rand::random::<[u8; 32]>();
    let mut cp = ControlPlane::new(format!("{base}/api"));
    cp.data_plane = "custody-e2e".into();
    cp.token = Some(token.clone());
    cp.dp_key = Some(DpKey(key));
    cp.jwks_url = None;
    let mut fleet = Fleet::start_with_cp(Some(cp)).await;
    // The CP seals even the empty LlmSim provider key with this plane key.
    fleet.executor(1).set_dp_key(key);
    for shard in [0, 1] {
        for version in [2, 3, 4, 5] {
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
    let capture = runtime_slack::ProviderCapture::start(&evidence).await;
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
        .env("AUTH_BASE_URL", format!("{base}/api"))
        .env("EVERRUNS_EGRESS_PROXY_URL", &capture.url)
        .env(
            "EVERRUNS_EGRESS_PROXY_SECRET",
            "runtime-fixture-proxy-secret-32-bytes",
        )
        .env("SSL_CERT_FILE", capture.ca())
        .env_remove("SSL_CERT_DIR")
        .env("DEPLOYMENT_GRADE", "dev")
        .env("SECRETS_ENCRYPTION_KEY", format!("kek-v1:{secret}"))
        .env("RATE_LIMIT_API_REQUESTS_PER_MINUTE", "0")
        .env("SESSION_SCHEDULER_POLL_INTERVAL_SECS", "1")
        .env("EVERRUNS_DATA_PLANE", "v2")
        .env("EVERRUNS_DEFAULT_DATA_PLANE", "custody-e2e")
        .env("EVERRUNS_DEFAULT_DATA_PLANE_URL", &gateway)
        .env("EVERRUNS_DP_TOKEN", &token)
        .env(
            "EVERRUNS_DP_KEY",
            base64::engine::general_purpose::STANDARD.encode(key),
        )
        .env("WORKER_GRPC_AUTH_TOKEN", &token)
        .env("SERVER_GRPC_BIND_ADDR", grpc_address.to_string())
        .env_remove("STORAGE_BLOB_BACKEND")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    drop(reserved);
    drop(grpc_reserved);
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

    // This is the production task worker over the CP's authenticated gRPC
    // link. DEV_MODE would replace the owned database and forbid v2 hosting.
    let worker_log = std::fs::File::create(evidence.join("worker.log")).unwrap();
    let worker_id = format!("runtime5-worker-{}", uuid::Uuid::new_v4().simple());
    let mut worker_command = Command::new(std::env::var("AGENTD_CUSTODY_WORKER_BIN").unwrap());
    worker_command.env_clear().current_dir(&evidence);
    for name in [
        "PATH",
        "LD_LIBRARY_PATH",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "TMPDIR",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(name) {
            worker_command.env(name, value);
        }
    }
    let _worker = Gate(
        worker_command
            .env("SERVER_GRPC_ADDRESS", grpc_address.to_string())
            .env("WORKER_GRPC_AUTH_TOKEN", &token)
            .env("WORKER_ID", &worker_id)
            .env("MAX_CONCURRENT_TASKS", "2")
            .env("CLAIM_BATCH_SIZE", "2")
            .env("WORKER_POLL_INTERVAL_MS", "50")
            .env("WORKER_POLL_BACKOFF_MAX_MS", "100")
            .stdout(worker_log.try_clone().unwrap())
            .stderr(worker_log)
            .spawn()
            .unwrap(),
    );
    until(
        "the actual task worker registered over authenticated gRPC",
        async || {
            sql(format!(
                "SELECT to_json(count(*)) FROM durable_workers WHERE id={} AND accepting_tasks",
                quoted(&worker_id)
            ))
            .await
            .as_i64()
                == Some(1)
        },
    )
    .await;
    checkpoint(&evidence, "runtime5-real-durable-worker-registered");

    everruns_core::mcp::trust_controller_origin(&base);
    // This is the actual authenticated producer, not a fixture catalog DTO.
    let response = http
        .get(format!("{base}/api/v1/injected/runtime-catalog"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "catalog {}",
        response.status()
    );
    let catalog: CapabilityCatalog = response.json().await.unwrap();
    catalog.validate().unwrap();
    assert!(
        catalog.hooks.credentials.is_some()
            && catalog.hooks.turn_discovery.is_some()
            && catalog.hooks.authority.is_some()
    );
    fleet.kill_executor(1);
    // Replacing the executor also replaces its operator-provided key.
    fleet
        .executor_with_host(1, everruns_agentd_testkit::host_with_catalog(catalog))
        .set_dp_key(key);
    let provider = cp_post(
        &http,
        &base,
        "/providers",
        json!({"name":"runtime-e2e","provider_type":"llmsim"}),
    )
    .await;
    let model = cp_post(
        &http,
        &base,
        &format!("/providers/{}/models", provider["id"].as_str().unwrap()),
        json!({"model_id":"files","display_name":"Runtime foreground","enabled":true}),
    )
    .await;
    let helper_provider = cp_post(
        &http,
        &base,
        "/providers",
        json!({"name":"runtime-helper","provider_type":"llmsim"}),
    )
    .await;
    let helper = cp_post(
        &http,
        &base,
        &format!(
            "/providers/{}/models",
            helper_provider["id"].as_str().unwrap()
        ),
        json!({"model_id":"files","display_name":"Runtime helper","enabled":true}),
    )
    .await;
    cp_post(&http,&base,&format!("/providers/{}/models",provider["id"].as_str().unwrap()),json!({"model_id":"llmsim-scenario-dreaming-empty","display_name":"Valid empty consolidation","enabled":true})).await;
    let harness = cp_post(
        &http,
        &base,
        "/harnesses",
        json!({"name":"runtime-e2e","display_name":"Runtime proof","system_prompt":""}),
    )
    .await;
    let agent=cp_post(&http,&base,"/agents",json!({"name":"runtime-e2e","harness_id":harness["id"],"default_model_id":model["id"],"system_prompt":"Answer.","capabilities":[
        {"ref":"bashkit_shell"},{"ref":"shell_code_mode","config":{"mode":"hybrid"}},
        {"ref":"platform","config":{"surface":"shell"}},
        {"ref":"user_mcp","config":{"use":true,"manage":true}},
        {"ref":"subagents","config":{"helper_models":[{"key":"fast","when":"quick work","target":{"type":"model","model_id":helper["id"]}}]}},
        {"ref":"memory"},
        {"ref":"dreaming","config":{"destinations":[{"mount":"/memory/user","path":"/runtime-proof.md"}],"trigger":{"mode":"after_turn","min_new_turns":1,"idle_after_seconds":0},"model":"llmsim-scenario-dreaming-empty","budget":{"max_cost_usd_per_day":null}}}
    ]})).await;
    let created = cp_post(
        &http,
        &base,
        "/sessions",
        json!({"agent_id":agent["id"],"title":"Runtime extraction proof"}),
    )
    .await;
    let session = created["id"].as_str().unwrap();
    let typed: SessionId = session.parse().unwrap();
    let owner = sql(format!(
        "SELECT to_json(org_id) FROM sessions WHERE id={}",
        quoted(&typed.uuid().to_string())
    ))
    .await
    .as_i64()
    .unwrap();
    let org = format!("org_{owner:032x}");
    until("typed runtime policy reaches actual fleet", async || {
        let (status, body) = request(
            &fleet.http,
            Method::GET,
            format!("{gateway}/shard/orgs/{org}/full"),
            None,
        )
        .await;
        status == 200
            && body
                .get("runtime_policy")
                .is_some_and(|value| !value.is_null())
            && body.to_string().contains(helper["id"].as_str().unwrap())
    })
    .await;
    // The replicated definition must contain the required profile, not native
    // adapters hidden behind the product capability registry.
    let state = image(
        fleet,
        session,
        placed(fleet, session).await["shard"].as_u64().unwrap() as u32,
    )
    .await;
    let serialized = state["definition"].to_string();
    for name in [
        "injected:platform_chat",
        "injected:agent_scripts",
        "injected:user_mcp",
        "runtime_services",
    ] {
        assert!(serialized.contains(name), "{state:#?}");
    }
    // Project the actual response before the shell bounds its tool preview.
    say(
        &http,
        &base,
        session,
        "sh everruns agents list | jq -r '.data[].name'",
    )
    .await;
    completed(fleet, session, 1, "runtime-e2e").await;
    checkpoint(&evidence, "runtime5-real-cp-platform-cli");
    cp_post(&http,&base,&format!("/agents/{}/scripts",agent["id"].as_str().unwrap()),json!({"name":"proof","description":"Runtime boundary proof","body":"echo runtime-script-ok"})).await;
    say(&http, &base, session, "sh tools scripts proof").await;
    completed(fleet, session, 2, "runtime-script-ok").await;
    checkpoint(&evidence, "runtime5-real-cp-saved-script-shell");
    let trigger=cp_post(&http,&base,&format!("/agents/{}/triggers",agent["id"].as_str().unwrap()),json!({"name":"runtime-script","cron_expression":"0 0 0 1 1 * 2099","message":"Run the proof script","session_mode":"session_per_invocation","script":{"script":"proof"},"enabled":true})).await;
    let fired = cp_post(
        &http,
        &base,
        &format!(
            "/agents/{}/triggers/{}/trigger",
            agent["id"].as_str().unwrap(),
            trigger["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    let unattended = fired["session_id"]
        .as_str()
        .expect("trigger dispatch names its real session");
    completed(fleet, unattended, 1, "runtime-script-ok").await;
    let unattended_events = fleet.events(unattended).await;
    assert!(
        unattended_events
            .iter()
            .any(|e| e.to_string().contains("Ran saved script")),
        "the trigger did not use the no-model script driver: {unattended_events:#?}"
    );
    checkpoint(&evidence, "runtime5-real-cp-unattended-script-trigger");

    // Personal tools run the real management handler under the original input.
    say(&http, &base, session, "call list_user_mcp_servers {}").await;
    fleet.turns(session, 3).await;
    let events = fleet.events(session).await;
    assert!(
        events.iter().any(|e| e["type"] == "tool.completed"
            && e["data"]["success"] == true
            && e.to_string().contains("list_user_mcp_servers")),
        "{events:#?}"
    );
    assert!(
        !events.iter().any(|e| e["type"] == "turn.failed"),
        "{events:#?}"
    );
    checkpoint(&evidence, "runtime5-real-cp-personal-management");
    let spawn = json!({"name":"runtime-helper","instructions":"answer 42","target":{"type":"subagent"},"mode":"foreground","model":"fast"});
    say(&http, &base, session, &format!("call spawn_agent {spawn}")).await;
    completed(fleet, session, 4, "42").await;
    // Task details belong to the shard; CP authority is checked below against
    // the canonical sessions row, independently of task observability.
    let (status, tasks) = request(
        &fleet.http,
        Method::GET,
        format!("{gateway}/v1/sessions/{session}/tasks"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{tasks}");
    assert!(
        tasks.to_string().contains("fast"),
        "helper key not recorded: {tasks}"
    );
    let rows = tasks
        .as_array()
        .or_else(|| tasks["data"].as_array())
        .expect("task list");
    let child = rows
        .iter()
        .find_map(|task| task["links"]["child_session_id"].as_str())
        .expect("completed child session");
    let child_image = image(
        fleet,
        child,
        placed(fleet, child).await["shard"].as_u64().unwrap() as u32,
    )
    .await;
    // Runtime ModelSpec names the managed provider key, not its CP row ID.
    assert_eq!(
        child_image["definition"]["model"]["provider"], helper_provider["name"],
        "{child_image:#?}"
    );
    assert_eq!(
        child_image["definition"]["model"]["model"], "files",
        "{child_image:#?}"
    );
    until("actual CP recorded the helper child", async || {
        sql(format!(
            "SELECT to_json(count(*)) FROM sessions WHERE parent_session_id={}",
            quoted(&typed.uuid().to_string())
        ))
        .await
        .as_i64()
        .is_some_and(|n| n > 0)
    })
    .await;
    // Detached creation left the public spawn_agent schema. An explicitly
    // composed operator tool drives its native delegate with this real input's
    // authority; it cannot take caller-selected identity or budget fields.
    say(
        &http,
        &base,
        session,
        "call runtime_fixture_detached_peer {}",
    )
    .await;
    completed(fleet, session, 5, "42").await;
    until("canonical CP detached authority and budget root", async || {
        // The input budget override is stored as the canonical root. Require
        // fork lineage as well, so the original root cannot satisfy this proof.
        let root = quoted(&typed.uuid().to_string());
        sql(format!("SELECT to_json(count(*)) FROM sessions WHERE parent_session_id IS NULL AND forked_from_session_id={root} AND root_session_id={root}"))
            .await
            .as_i64() == Some(1)
    }).await;
    checkpoint(&evidence, "runtime5-real-cp-helper-model-and-authority");
    // The CP's separate scheduler consumes the committed turn stream, imports
    // state once, runs the real provider driver and records a successful empty
    // consolidation. No executor Dreaming runner exists in this build.
    until("external dreaming generated and completed", async || {
        let events = fleet.events(session).await;
        events.iter().any(|e| {
            e["type"] == "dreaming.activity"
                && e["data"]["status"] == "generated"
                && e["data"]["model"] == "llmsim-scenario-dreaming-empty"
        }) && events
            .iter()
            .any(|e| e["type"] == "dreaming.activity" && e["data"]["status"] == "completed")
    })
    .await;
    let durable = sql(format!(
        "SELECT row_to_json(w) FROM dp_dreaming_work w WHERE session_id={}",
        quoted(&typed.uuid().to_string())
    ))
    .await;
    assert_eq!(durable["imported"], true, "{durable}");
    assert!(durable["after_sequence"].as_i64().unwrap() > 0, "{durable}");
    let encrypted=sql(format!("SELECT to_json(count(*)) FROM dreaming_state WHERE org_id={owner} AND session_id={} AND value_encrypted IS NOT NULL",quoted(&typed.uuid().to_string()))).await;
    assert!(
        encrypted.as_i64().is_some_and(|n| n > 0),
        "external state was not durable/encrypted: {encrypted}"
    );
    checkpoint(&evidence, "runtime5-real-cp-external-dreaming");
    runtime_slack::prove(
        fleet,
        &http,
        &base,
        runtime_slack::Input {
            harness: &harness,
            model: &model,
            capture: &capture,
            evidence: &evidence,
            link_token: &token,
            org: &org,
        },
    )
    .await;
    std::fs::write(evidence.join("report.json"),serde_json::to_vec_pretty(&json!({"ok":true,"executed_cases":1,"runtime5":true,"session":session,"platform_cli":true,"saved_scripts":true,"personal_management":true,"helper_model":true,"external_dreaming":true,"conversation_delivery":{"cp_fleet":"real","provider":"owned_local_tls_capture","earlier_reply_thread":true,"requester_wake_top_level":true,"forged_reference_refused":true}})).unwrap()).unwrap();
}
