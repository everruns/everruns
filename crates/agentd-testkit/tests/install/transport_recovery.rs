//! Real CLI listeners and process death complement the in-process install cases.
use super::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Instant;

const OWNER_KEY: &str = "0123456789abcdef0123456789";
const OTHER_KEY: &str = "9876543210abcdef9876543210";

struct Process(Child, PathBuf);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Process {
    fn log_tail(&self) -> String {
        use std::io::{Read, Seek, SeekFrom};
        let read = || -> std::io::Result<String> {
            let mut file = std::fs::File::open(&self.1)?;
            let bytes = file.metadata()?.len().min(16 << 10);
            file.seek(SeekFrom::End(-(bytes as i64)))?;
            let mut tail = Vec::new();
            file.take(bytes).read_to_end(&mut tail)?;
            Ok(String::from_utf8_lossy(&tail).into_owned())
        };
        read().unwrap_or_else(|error| format!("could not read owned CLI log: {error}"))
    }
    fn sigkill(&mut self) {
        self.0.kill().unwrap(); // std Child::kill is SIGKILL on these Unix nodes.
        let status = self.0.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }
}

fn address() -> std::net::SocketAddr {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap()
}

fn launch(
    root: &Path,
    addr: std::net::SocketAddr,
    name: &str,
    tls: Option<(&Certificates, bool)>,
    jwks: Option<&str>,
    delay: u64,
) -> Process {
    let keys = root.join("api-keys");
    std::fs::write(&keys, format!("owner:{OWNER_KEY}\nother:{OTHER_KEY}\n")).unwrap();
    let log_path = root.join(format!("{name}.log"));
    let log = std::fs::File::create(&log_path).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd-testnode"));
    command.env_clear();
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
        .args(["serve", "--data"])
        .arg(root.join("data"))
        .args(["--listen", &addr.to_string(), "--api-keys-file"])
        .arg(keys)
        .args([
            "--env-secrets=false",
            "--slots",
            "2",
            "--memory-budget-mb",
            "256",
        ])
        .env("AGENTD_MODEL_DELAY_MS", delay.to_string())
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    if let Some((certificates, mtls)) = tls {
        command
            .arg("--tls-cert")
            .arg(certificates.path("server.pem"))
            .arg("--tls-key")
            .arg(certificates.path("server.key"));
        if mtls {
            command.arg("--client-ca").arg(certificates.path("ca.pem"));
        }
    }
    if let Some(jwks) = jwks {
        command.env("AGENTD_JWKS_URL", jwks);
    }
    Process(command.spawn().unwrap(), log_path)
}

async fn health(process: &mut Process, http: &reqwest::Client, base: &str) {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        assert!(
            process.0.try_wait().unwrap().is_none(),
            "CLI server exited; owned fixture log tail:\n{}",
            process.log_tail()
        );
        if http
            .get(format!("{base}/health"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "CLI server did not become healthy; owned fixture log tail:\n{}",
            process.log_tail()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn client(base: &str, http: reqwest::Client, key: Option<&str>) -> Client {
    Client {
        base: base.into(),
        http,
        key: key.map(str::to_owned),
    }
}

struct Certificates(PathBuf);
impl Certificates {
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    async fn generate(root: &Path) -> Self {
        let certificates = Self(root.join("certificates"));
        std::fs::create_dir(&certificates.0).unwrap();
        for ca in ["ca", "untrusted"] {
            certificates
                .openssl(&[
                    "req",
                    "-x509",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-days",
                    "1",
                    "-keyout",
                    &format!("{ca}.key"),
                    "-out",
                    &format!("{ca}.pem"),
                    "-subj",
                    &format!("/CN={ca}"),
                    "-addext",
                    "basicConstraints=critical,CA:TRUE",
                    "-addext",
                    "keyUsage=critical,keyCertSign,cRLSign",
                ])
                .await;
        }
        for (name, ca, usage) in [
            ("server", "ca", "serverAuth"),
            ("client", "ca", "clientAuth"),
            ("wrong-client", "untrusted", "clientAuth"),
        ] {
            certificates
                .openssl(&[
                    "req",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-keyout",
                    &format!("{name}.key"),
                    "-out",
                    &format!("{name}.csr"),
                    "-subj",
                    &format!("/CN={name}"),
                ])
                .await;
            std::fs::write(certificates.path("extensions"), format!("basicConstraints=critical,CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage={usage}\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")).unwrap();
            certificates
                .openssl(&[
                    "x509",
                    "-req",
                    "-in",
                    &format!("{name}.csr"),
                    "-CA",
                    &format!("{ca}.pem"),
                    "-CAkey",
                    &format!("{ca}.key"),
                    "-CAcreateserial",
                    "-days",
                    "1",
                    "-extfile",
                    "extensions",
                    "-out",
                    &format!("{name}.pem"),
                ])
                .await;
        }
        certificates
    }
    async fn openssl(&self, args: &[&str]) {
        let output = tokio::process::Command::new("openssl")
            .args(args)
            .current_dir(&self.0)
            .output()
            .await
            .expect("openssl is required for the real TLS install fixture");
        assert!(
            output.status.success(),
            "certificate fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fn http(&self, identity: Option<&str>, trust: &str) -> reqwest::Client {
        let root = reqwest::Certificate::from_pem(
            &std::fs::read(self.path(&format!("{trust}.pem"))).unwrap(),
        )
        .unwrap();
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([root])
            .timeout(Duration::from_secs(5));
        if let Some(name) = identity {
            let mut pem = std::fs::read(self.path(&format!("{name}.pem"))).unwrap();
            pem.extend(std::fs::read(self.path(&format!("{name}.key"))).unwrap());
            client = client.identity(reqwest::Identity::from_pem(&pem).unwrap());
        }
        client.build().unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_tls_keeps_api_key_and_jwks_auth_and_rejects_wrong_trust_and_scope() {
    use reqwest::Method;
    let root = tempfile::tempdir().unwrap();
    let certificates = Certificates::generate(root.path()).await;
    let cp = everruns_agentd_testkit::fake_cp::FakeCp::start()
        .await
        .unwrap();
    let addr = address();
    let base = format!("https://{addr}");
    let mut process = launch(
        root.path(),
        addr,
        "tls",
        Some((&certificates, false)),
        Some(&cp.jwks_url()),
        50,
    );
    let http = certificates.http(None, "ca");
    health(&mut process, &http, &base).await;
    let anonymous = client(&base, http.clone(), None);
    assert_eq!(anonymous.call(Method::GET, "/v1/agents", None).await.0, 401);
    let wrong = client(&base, http.clone(), Some("wrong-api-key-0123456789"));
    assert_eq!(wrong.call(Method::GET, "/v1/agents", None).await.0, 401);
    let owner = client(&base, http.clone(), Some(OWNER_KEY));
    let pushed = owner.ready(Method::PUT, "/v1/agents/tls", json!({"name":"tls", "instructions":"Answer.", "model":{"provider":"llmsim","model":"echo"}})).await;
    assert_eq!(pushed["revision"], 1);
    let admin = cp.org_token("install", "admin").unwrap();
    assert_eq!(
        client(&base, http.clone(), Some(&admin))
            .call(Method::GET, "/v1/agents", None)
            .await
            .0,
        200
    );
    let narrow = cp.org_token("install", "sessions:write").unwrap();
    let expired = cp
        .signer
        .token("install", "dp-local", "admin", -60)
        .unwrap();
    let impostor = everruns_agentd_testkit::signer::Signer::new("dpk_cp-key-1")
        .unwrap()
        .token("install", "dp-local", "admin", 600)
        .unwrap();
    // A namespace token gets in but drives only its namespace's sessions:
    // the namespace's agents are the controller's.
    assert_eq!(
        client(&base, http.clone(), Some(&narrow))
            .call(Method::GET, "/v1/agents", None)
            .await
            .0,
        403
    );
    for token in [expired, impostor] {
        assert_eq!(
            client(&base, http.clone(), Some(&token))
                .call(Method::GET, "/v1/agents", None)
                .await
                .0,
            401
        );
    }
    assert!(
        certificates
            .http(None, "untrusted")
            .get(format!("{base}/health"))
            .send()
            .await
            .is_err(),
        "an untrusted server certificate was accepted"
    );
    let plaintext = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
        .get(format!("http://{addr}/health"))
        .send()
        .await;
    assert!(
        plaintext.is_err() || !plaintext.unwrap().status().is_success(),
        "TLS listener accepted plaintext health"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_mtls_requires_the_trusted_client_certificate_even_with_a_valid_bearer() {
    use reqwest::Method;
    let root = tempfile::tempdir().unwrap();
    let certificates = Certificates::generate(root.path()).await;
    let addr = address();
    let base = format!("https://{addr}");
    let mut process = launch(
        root.path(),
        addr,
        "mtls",
        Some((&certificates, true)),
        None,
        50,
    );
    let trusted = certificates.http(Some("client"), "ca");
    health(&mut process, &trusted, &base).await;
    for identity in [None, Some("wrong-client")] {
        assert!(
            certificates
                .http(identity, "ca")
                .get(format!("{base}/v1/agents"))
                .bearer_auth(OWNER_KEY)
                .send()
                .await
                .is_err(),
            "mTLS admitted a missing/untrusted client certificate"
        );
    }
    let owner = client(&base, trusted.clone(), None);
    let pushed = owner.ready(Method::PUT, "/v1/agents/mtls", json!({"name":"mtls", "instructions":"Answer.", "model":{"provider":"llmsim","model":"echo"}})).await;
    assert_eq!(pushed["revision"], 1);
    assert_eq!(
        client(&base, trusted, Some("wrong-bearer"))
            .call(Method::GET, "/v1/agents", None)
            .await
            .0,
        200,
        "the trusted certificate independently authenticates the caller"
    );
}

async fn events(client: &Client, session: &str) -> Vec<Value> {
    let (status, body) = client
        .call(
            reqwest::Method::GET,
            &format!("/v1/sessions/{session}/events"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    body["data"].as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_sigkill_mid_turn_reopens_controller_keys_and_original_history() {
    use reqwest::Method;
    let root = tempfile::tempdir().unwrap();
    let addr = address();
    let base = format!("http://{addr}");
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut process = launch(root.path(), addr, "before-kill", None, None, 3000);
    health(&mut process, &http, &base).await;
    let owner = client(&base, http.clone(), Some(OWNER_KEY));
    for version in [2, 3, 4] {
        owner
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({"version":version}),
            )
            .await;
    }
    owner.ready(Method::PUT, "/v1/agents/recover", json!({"name":"recover", "instructions":"Answer.", "model":{"provider":"llmsim","model":"slow-chat"}})).await;
    let created = owner
        .ready(Method::POST, "/v1/sessions", json!({"agent_id":"recover"}))
        .await;
    let session = created["id"].as_str().unwrap();
    let first = owner
        .ready(
            Method::POST,
            &format!("/v1/sessions/{session}/messages?wait=true"),
            json!({"text":"acknowledged-before-kill"}),
        )
        .await;
    assert_eq!(first["status"], "completed", "{first}");
    let baseline = events(&owner, session).await;
    let baseline_ids: Vec<_> = baseline
        .iter()
        .map(|event| event["id"].as_str().unwrap().to_owned())
        .collect();
    let before_reasons = baseline
        .iter()
        .filter(|event| event["type"] == "reason.started")
        .count();
    let (_, controller) = owner.call(Method::GET, "/v1/controller", None).await;
    assert_eq!(controller["controller"], "owner");
    let data = root.path().join("data");
    let keys = (
        std::fs::read(data.join("dp.key")).unwrap(),
        std::fs::read(data.join("fleet.token")).unwrap(),
    );
    let id = everruns_contracts::typed_id::MessageId::new().to_string();
    owner
        .ready(
            Method::POST,
            &format!("/v1/sessions/{session}/messages"),
            json!({"text":"interrupted-once", "id":id}),
        )
        .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let current = events(&owner, session).await;
        if current
            .iter()
            .filter(|event| event["type"] == "reason.started")
            .count()
            > before_reasons
        {
            assert_eq!(
                current
                    .iter()
                    .filter(|event| event["type"] == "turn.completed")
                    .count(),
                1,
                "kill must interrupt a real model call"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "second turn never entered its model call"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    process.sigkill();
    drop(process);
    let mut restarted = launch(root.path(), addr, "after-kill", None, None, 50);
    health(&mut restarted, &http, &base).await;
    assert!(
        std::fs::read(data.join("dp.key")).unwrap() == keys.0,
        "persisted data key changed after SIGKILL"
    );
    assert!(
        std::fs::read(data.join("fleet.token")).unwrap() == keys.1,
        "persisted fleet token changed after SIGKILL"
    );
    let (status, recovered_controller) = owner.call(Method::GET, "/v1/controller", None).await;
    assert_eq!(status, 200);
    assert_eq!(recovered_controller, controller);
    let other = client(&base, http, Some(OTHER_KEY));
    assert_eq!(other.call(Method::PUT, "/v1/agents/recover", Some(json!({"name":"recover", "instructions":"takeover", "model":{"provider":"llmsim","model":"echo"}}))).await.0, 403);
    // Retry the exact acknowledged admission after the crash; one input survives.
    owner
        .ready(
            Method::POST,
            &format!("/v1/sessions/{session}/messages"),
            json!({"text":"interrupted-once", "id":id}),
        )
        .await;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let current = events(&owner, session).await;
        if current
            .iter()
            .filter(|event| event["type"] == "turn.completed")
            .count()
            == 2
        {
            assert!(
                baseline_ids
                    .iter()
                    .all(|id| current.iter().any(|event| event["id"] == *id)),
                "acknowledged history was lost across SIGKILL"
            );
            assert_eq!(
                current
                    .iter()
                    .filter(|event| event["type"] == "input.message"
                        && event["data"]["message"]["id"] == id)
                    .count(),
                1
            );
            assert!(
                !current
                    .iter()
                    .any(|event| event["type"] == "turn.failed" || event["type"] == "turn.sealed")
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "interrupted turn did not recover"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_run_and_inspect_clis_use_the_authenticated_standalone_api() {
    use reqwest::Method;
    let root = tempfile::tempdir().unwrap();
    let addr = address();
    let base = format!("http://{addr}");
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut process = launch(root.path(), addr, "cli-smoke", None, None, 50);
    health(&mut process, &http, &base).await;
    client(&base, http, Some(OWNER_KEY)).ready(Method::PUT, "/v1/agents/cli-smoke",
        json!({"name":"cli-smoke","instructions":"Answer.","model":{"provider":"llmsim","model":"echo"}})).await;
    let command = |args: &[&str], key: Option<&str>| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_agentd-testnode"));
        command.args(args).env_clear().kill_on_drop(true);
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
        if let Some(key) = key {
            command.env("AGENTD_API_KEY", key);
        }
        command
    };
    let run = tokio::time::timeout(
        Duration::from_secs(45),
        command(
            &["run", "cli-smoke", "hello", "--url", &base],
            Some(OWNER_KEY),
        )
        .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(run.status.success(), "actual run CLI failed");
    assert!(
        String::from_utf8(run.stdout).unwrap().contains("done."),
        "run CLI omitted the completed model answer"
    );
    let args = ["inspect", "--url", &base, "--json", "shards"];
    let inspect = tokio::time::timeout(
        Duration::from_secs(30),
        command(&args, Some(OWNER_KEY)).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(inspect.status.success(), "actual inspect CLI failed");
    let reports: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    // The inspector's established JSON contract is keyed by shard, with
    // node/report pairs. Require a real report: a gateway that omits its
    // private fleet credential otherwise returns a successful all-null map.
    let reports: std::collections::BTreeMap<
        u32,
        Vec<(u64, Option<everruns_agentd::inspect::ShardReport>)>,
    > = serde_json::from_value(reports).unwrap();
    let nodes = reports.get(&0).expect("the standalone shard is listed");
    assert_eq!(nodes.len(), 1);
    let (node, report) = &nodes[0];
    assert_eq!(*node, 1);
    let report = report.as_ref().expect("the authenticated shard answered");
    assert_eq!(report.shard, 0);
    assert_eq!(report.node, 1);
    for credential in [None, Some("incorrect-cli-credential")] {
        let refused =
            tokio::time::timeout(Duration::from_secs(30), command(&args, credential).output())
                .await
                .unwrap()
                .unwrap();
        assert!(
            !refused.status.success(),
            "inspect CLI accepted missing/invalid authentication"
        );
    }
}
