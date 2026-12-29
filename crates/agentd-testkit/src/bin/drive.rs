//! Load and invariant checks against a running shard fleet.
//!
//! ```text
//! agentd-drive load  --gateways http://127.0.0.1:7101 --agent worker --sessions 1000 --turns 3
//! agentd-drive check --gateways http://127.0.0.1:7101 --sessions-file s.txt --turns 3 --ledger l.txt
//! ```
//!
//! Against a data plane joined to a control plane, the gateways want an org
//! token: `--control-plane https://app.example.com/api --org <public id>`
//! with the org member's API key in `EVERRUNS_API_KEY`
//! (`everruns_agentd_testkit::org_token`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use eventsource_stream::Eventsource;
use everruns_agentd_testkit::org_token::OrgToken;
use futures::stream::{self, StreamExt};
use serde_json::{Value, json};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Create sessions and run turns in each; report throughput and latency.
    Load {
        /// Comma-separated gateway base URLs; requests rotate across them.
        #[arg(long)]
        gateways: String,
        /// The agent every session runs: a test definition by name (see
        /// `everruns_agentd_testkit::definition`), `@path` to a JSON definition,
        /// or `mix` for the step 11.7 feature mix (see [`MIX_FEATURES`]).
        #[arg(long, default_value = "worker")]
        agent: String,
        #[arg(long, default_value = "100")]
        sessions: usize,
        #[arg(long, default_value = "1")]
        turns: u64,
        /// Sessions driven at once.
        #[arg(long, default_value = "200")]
        concurrency: usize,
        /// Write created session ids here.
        #[arg(long)]
        sessions_file: Option<PathBuf>,
        /// Keep retrying failed requests (for chaos runs).
        #[arg(long)]
        persistent: bool,
        /// Everruns llmsim scenarios to play (needs `--agent sim`): a
        /// comma-separated list, session `i` playing entry `i mod n`, or
        /// `mix` for a production-like blend.
        #[arg(long, default_value = "")]
        scenarios: String,
        /// Open loop: start new sessions at this mean rate per second
        /// (Poisson arrivals) instead of all at once. `--sessions` then caps
        /// how many start (0: no cap), and `--concurrency` is ignored.
        #[arg(long, default_value = "0")]
        rate: f64,
        /// With `--rate`: keep starting sessions for this many seconds.
        #[arg(long, default_value = "60")]
        duration: f64,
        /// Mean pause between a session's turns, in seconds (exponential,
        /// like a person reading and typing). 0: send the next message as
        /// soon as the turn ends.
        #[arg(long, default_value = "0")]
        think: f64,
        /// Qualification clock in seconds per steady turn. One turn on arrival,
        /// ten at this interval after the ramp, then five at triple rate.
        #[arg(long)]
        steady_interval: Option<f64>,
        /// Share of sessions (0 to 1) that also hold the session's SSE
        /// stream open for their whole run, as a browser does: heavy
        /// streaming next to the turns. Turns still finish through `wait`.
        #[arg(long, default_value = "0")]
        stream: f64,
        /// With `--rate`: bursts on top of the arrivals, `secs:sessions`
        /// comma-separated (`600:5000` starts 5 000 sessions at once ten
        /// minutes in).
        #[arg(long, default_value = "")]
        bursts: String,
        /// Pad every message to at least this many bytes: long histories
        /// and big inputs instead of one-line turns.
        #[arg(long, default_value = "0")]
        message_bytes: usize,
        #[command(flatten)]
        join: Join,
    },
    /// Print a test agent's definition (what a client sends to create a
    /// session running it).
    Agent { name: String },
    /// Verify every session's log against the durability invariants.
    Check {
        #[arg(long)]
        gateways: String,
        #[arg(long)]
        sessions_file: PathBuf,
        #[arg(long)]
        turns: u64,
        #[arg(long)]
        ledger: Option<PathBuf>,
        #[command(flatten)]
        join: Join,
    },
}

/// Sign in as an org of the control plane the fleet is joined to.
#[derive(Args, Clone)]
struct Join {
    /// The control plane's API base (`https://app.example.com/api`). Without
    /// it, requests carry no org token (a fleet run on its own).
    #[arg(long)]
    control_plane: Option<String>,
    /// The org's public id.
    #[arg(long, requires = "control_plane")]
    org: Option<String>,
    /// An API key of a member of the org.
    #[arg(long, env = "EVERRUNS_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

impl Join {
    fn token(self) -> anyhow::Result<Option<Arc<OrgToken>>> {
        let Some(control_plane) = self.control_plane else {
            return Ok(None);
        };
        let org = self
            .org
            .ok_or_else(|| anyhow::anyhow!("--control-plane needs --org"))?;
        let key = self
            .api_key
            .ok_or_else(|| anyhow::anyhow!("--control-plane needs EVERRUNS_API_KEY"))?;
        Ok(Some(Arc::new(OrgToken::new(&control_plane, key, org)?)))
    }
}

struct Client {
    http: reqwest::Client,
    gateways: Arc<[String]>,
    next: AtomicUsize,
    persistent: bool,
    /// Requests a shard refused for being short of memory (429).
    shed: AtomicUsize,
    /// Pad messages to this many bytes (`--message-bytes`).
    message_bytes: usize,
    /// The org token every request carries (`--control-plane`).
    token: Option<Arc<OrgToken>>,
}

/// How long a request keeps retrying refusals for load (429).
///
/// Decision: a 429 is the fleet shedding load on purpose, not a failure:
/// the driver waits as asked and sends the same request again (message ids
/// make that safe), the way a well-behaved client does. Only a fleet that
/// sheds for this long fails the request.
const SHED_DEADLINE: Duration = Duration::from_secs(1800);

impl Client {
    fn base(&self) -> &str {
        &self.gateways[self.next.fetch_add(1, Ordering::Relaxed) % self.gateways.len()]
    }

    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> anyhow::Result<Value> {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(if self.persistent { 600 } else { 60 });
        let mut refused = false;
        loop {
            let url = format!("{}{path}", self.base());
            let mut request = match (method, body) {
                ("POST", Some(body)) => self.http.post(url).json(body),
                _ => self.http.get(url),
            };
            let token = match &self.token {
                Some(source) => Some(source.get().await?),
                None => None,
            };
            if let Some(token) = &token {
                request = request.header(everruns_agentd::org_token::HEADER, &**token);
            }
            match request.timeout(Duration::from_secs(60)).send().await {
                Ok(response) if response.status().is_success() => {
                    return Ok(response.json().await?);
                }
                // The token ran out under us: once more with a new one.
                Ok(response)
                    if response.status() == reqwest::StatusCode::UNAUTHORIZED
                        && !refused
                        && let (Some(source), Some(token)) = (&self.token, &token) =>
                {
                    drop(response);
                    source.refused(token);
                    refused = true;
                }
                // A turn wait past its deadline (only `/wait` answers 504 as
                // "not yet"): the caller polls again. A 504 anywhere else (a
                // proxy on create or send) stays an error.
                Ok(response)
                    if response.status() == reqwest::StatusCode::GATEWAY_TIMEOUT
                        && path.contains("/wait?") =>
                {
                    return Err(anyhow::Error::new(NotYet(path.to_owned())));
                }
                Ok(response)
                    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
                        && started.elapsed() < SHED_DEADLINE =>
                {
                    self.shed.fetch_add(1, Ordering::Relaxed);
                    let secs = response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()?.parse::<f64>().ok())
                        .unwrap_or(2.0);
                    // Jitter, so refused callers do not all come back at once.
                    let wait = secs * (1.0 + rand::random::<f64>());
                    tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                }
                Ok(response) if !self.persistent || Instant::now() > deadline => {
                    let status = response.status();
                    anyhow::bail!(
                        "{method} {path}: {status} {}",
                        response.text().await.unwrap_or_default()
                    )
                }
                Err(error) if !self.persistent || Instant::now() > deadline => {
                    return Err(error.into());
                }
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }
}

/// The message for `turn` of `turns`: a scenario marker makes the sim agent
/// play it, a `feature:` one says what a feature-mix agent does
/// ([`feature_text`]); padded to `bytes` (`--message-bytes`).
fn text(scenario: &str, turn: u64, turns: u64, bytes: usize) -> String {
    if let Some(feature) = scenario.strip_prefix("feature:") {
        return feature_text(feature, turn, turns, bytes);
    }
    let mut text = if scenario.is_empty() {
        format!("turn {turn}")
    } else {
        format!("[[llmsim:{scenario}]] turn {turn}")
    };
    if text.len() < bytes {
        text.push(' ');
        let words = "lorem ipsum dolor sit amet ".repeat(bytes / 27 + 1);
        text.push_str(&words[..bytes - text.len()]);
    }
    text
}

/// What a feature-mix session (`--agent mix`) says on `turn` of `turns`.
/// Odd turns write a note, even ones read the last one back; on top of that:
/// - `schedule`: the last turn also sets a one-shot schedule a minute out,
///   so its run lands after the driver stopped counting the session's turns;
/// - `team`: the first turn asks a subagent (a session of its own) and
///   waits for its answer;
/// - `mcp`: every turn calls the stub MCP server's `lookup`;
/// - `sandbox`: the notes live in its managed sandbox.
fn feature_text(feature: &str, turn: u64, turns: u64, bytes: usize) -> String {
    match feature {
        "schedule" if turn == turns => {
            let at = chrono::Utc::now() + chrono::Duration::seconds(60);
            format!(
                "at {} wake up",
                at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            )
        }
        "team" if turn == 1 => "ask answer 42".to_string(),
        "mcp" => format!("mcp term {turn}"),
        _ if turn % 2 == 1 => {
            let mut note = format!("write /notes/{turn}.md note {turn}");
            if note.len() < bytes {
                note.push(' ');
                note.push_str(&"lorem ipsum ".repeat((bytes - note.len()) / 12 + 1));
            }
            note
        }
        _ => format!("read /notes/{}.md", turn - 1),
    }
}

/// `secs:sessions,...` (`--bursts`), in time order.
fn burst_list(arg: &str) -> anyhow::Result<Vec<(f64, usize)>> {
    let mut out = arg
        .split(',')
        .filter(|b| !b.trim().is_empty())
        .map(|b| {
            let (at, n) = b
                .trim()
                .split_once(':')
                .ok_or_else(|| anyhow::anyhow!("burst {b}: want secs:sessions"))?;
            anyhow::Ok((at.parse::<f64>()?, n.parse::<usize>()?))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// One session's admit and turn latencies, and its scenario.
type SessionRun = (Vec<u128>, Vec<u128>, String);

fn percentile(sorted: &[u128], q: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() as f64 - 1.0) * q) as usize]
}

fn summary(mut samples: Vec<u128>) -> Value {
    samples.sort_unstable();
    json!({
        "count": samples.len(),
        "p50_ms": percentile(&samples, 0.5) as f64 / 1000.0,
        "p90_ms": percentile(&samples, 0.9) as f64 / 1000.0,
        "p99_ms": percentile(&samples, 0.99) as f64 / 1000.0,
        "max_ms": samples.last().copied().unwrap_or(0) as f64 / 1000.0,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Mode::Load {
            gateways,
            agent,
            sessions,
            turns,
            concurrency,
            sessions_file,
            persistent,
            scenarios,
            rate,
            duration,
            think,
            steady_interval,
            stream,
            bursts,
            message_bytes,
            join,
        } => {
            let shape = Shape {
                sessions,
                turns,
                concurrency,
                rate,
                duration,
                think,
                steady_interval,
                stream,
                bursts: burst_list(&bursts)?,
                message_bytes,
            };
            load(
                gateways,
                agent,
                shape,
                sessions_file,
                persistent,
                scenario_list(&scenarios),
                join.token()?,
            )
            .await
        }
        Mode::Check {
            gateways,
            sessions_file,
            turns,
            ledger,
            join,
        } => check(gateways, sessions_file, turns, ledger, join.token()?).await,
        Mode::Agent { name } => {
            let definition = everruns_agentd_testkit::definition(&name)
                .ok_or_else(|| anyhow::anyhow!("no test agent {name}"))?;
            println!("{}", serde_json::to_string_pretty(&definition)?);
            Ok(())
        }
    }
}

#[expect(
    clippy::expect_used,
    reason = "a client with no TLS config only fails to build when the TLS backend cannot start, and the driver is useless without one"
)]
fn client(gateways: &str, persistent: bool, token: Option<Arc<OrgToken>>) -> Arc<Client> {
    Arc::new(Client {
        http: reqwest::Client::builder()
            .no_proxy() // fleet traffic is direct, whatever the system proxy says
            .pool_max_idle_per_host(1024)
            .tcp_nodelay(true)
            .build()
            .expect("client"),
        gateways: gateways.split(',').map(|s| s.trim().to_string()).collect(),
        next: AtomicUsize::new(0),
        persistent,
        shed: AtomicUsize::new(0),
        message_bytes: 0,
        token,
    })
}

/// A production-like blend of the Everruns llmsim scenarios, weighted by
/// repetition: mostly short chat and tool-using research turns, some
/// reasoning, long answers, slow first tokens, a rate limit and long tools.
const MIX: &[&str] = &[
    "chat-short",
    "chat-short",
    "chat-short",
    "chat-short",
    "sol-agent",
    "sol-agent",
    "luna-agent",
    "research-3-tools",
    "file-research",
    "parallel-tools",
    "thinking",
    "long-answer",
    "slow-first-token",
    "flaky-429",
    "long-tool",
];

fn scenario_list(arg: &str) -> Vec<String> {
    match arg.trim() {
        "" => Vec::new(),
        "mix" => MIX.iter().map(|s| s.to_string()).collect(),
        list => list.split(',').map(|s| s.trim().to_string()).collect(),
    }
}

/// The step 11.7 feature mix (`--agent mix`), by repetition over 20
/// sessions: half chat (the llmsim [`MIX`]), and the rest using session
/// files, schedules, subagents, an MCP server and a managed sandbox (one in
/// twenty: a real one per agent would cost more than the run).
const MIX_FEATURES: &[&str] = &[
    "chat", "files", "chat", "schedule", "chat", "team", "chat", "mcp", "chat", "files", "chat",
    "schedule", "chat", "team", "chat", "mcp", "chat", "files", "chat", "sandbox",
];

/// The definition a feature-mix session runs.
fn feature_agent(feature: &str) -> anyhow::Result<Value> {
    let name = match feature {
        "chat" => "sim",
        "files" | "schedule" => "files",
        "team" => "team",
        "mcp" => "mcp",
        "sandbox" => "sandbox",
        other => anyhow::bail!("no feature {other}"),
    };
    let mut agent = everruns_agentd_testkit::definition(name)
        .ok_or_else(|| anyhow::anyhow!("no test agent {name}"))?;
    if feature == "sandbox" {
        // About a warm provider: 1.5 s to create, 50 ms a call.
        agent["capabilities"] = json!([everruns_agentd_testkit::local_sandbox::capability(
            50, 1_500
        )]);
    }
    if feature == "files" || feature == "schedule" || feature == "team" {
        // `team` already names its capability; it also keeps notes.
        let mut capabilities = agent["capabilities"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for capability in ["session_file_system", "session_schedule"] {
            if !capabilities.iter().any(|c| c["ref"] == capability) {
                capabilities.push(json!({ "ref": capability }));
            }
        }
        agent["capabilities"] = Value::Array(capabilities);
    }
    Ok(agent)
}

/// Session `i`'s agent and scenario label: the one agent with the
/// scenarios in turn, or the feature mix.
struct Plans {
    mix: Option<HashMap<&'static str, Value>>,
    agent: Value,
    scenarios: Vec<String>,
}

impl Plans {
    fn new(agent: &str, scenarios: Vec<String>) -> anyhow::Result<Self> {
        if agent == "mix" {
            let mut mix = HashMap::new();
            for feature in MIX_FEATURES {
                mix.insert(*feature, feature_agent(feature)?);
            }
            return Ok(Self {
                mix: Some(mix),
                agent: Value::Null,
                scenarios: Vec::new(),
            });
        }
        // The client owns the agent: every session carries its definition.
        let agent: Value = match agent.strip_prefix('@') {
            Some(path) => serde_json::from_str(&std::fs::read_to_string(path)?)?,
            None => everruns_agentd_testkit::definition(agent)
                .ok_or_else(|| anyhow::anyhow!("no test agent {agent}"))?,
        };
        Ok(Self {
            mix: None,
            agent,
            scenarios,
        })
    }

    fn get(&self, i: usize) -> (Value, String) {
        match &self.mix {
            Some(mix) => {
                let feature = MIX_FEATURES[i % MIX_FEATURES.len()];
                let label = if feature == "chat" {
                    // Successive chat sessions walk the llmsim mix.
                    MIX[(i / MIX_FEATURES.len()) % MIX.len()].to_string()
                } else {
                    format!("feature:{feature}")
                };
                (mix[feature].clone(), label)
            }
            None if self.scenarios.is_empty() => (self.agent.clone(), String::new()),
            None => (
                self.agent.clone(),
                self.scenarios[i % self.scenarios.len()].clone(),
            ),
        }
    }
}

/// How a load run creates sessions and paces their turns.
struct Shape {
    sessions: usize,
    turns: u64,
    concurrency: usize,
    rate: f64,
    duration: f64,
    think: f64,
    steady_interval: Option<f64>,
    stream: f64,
    bursts: Vec<(f64, usize)>,
    message_bytes: usize,
}

/// An exponential sample with this mean, capped at five means (a person
/// who wandered off for an hour would only stretch the run).
fn exponential(mean: f64) -> Duration {
    if mean <= 0.0 {
        return Duration::ZERO;
    }
    let u: f64 = rand::random::<f64>().max(1e-12);
    Duration::from_secs_f64((-u.ln() * mean).min(5.0 * mean))
}

async fn create(client: &Client, agent: &Value) -> anyhow::Result<String> {
    let session = client
        .send("POST", "/v1/sessions", Some(&json!({ "agent": agent })))
        .await?;
    Ok(session["id"].as_str().unwrap_or_default().to_string())
}

/// Every fifth session in a 15-entry mix sampled just three scenarios.
/// Shuffle the exact quota independently of plan order. Unbounded arrivals
/// repeat a prime-length sample, coprime with both built-in mixes.
fn stream_sample(sessions: usize, share: f64) -> Vec<bool> {
    use rand::{SeedableRng, rngs::StdRng, seq::SliceRandom};
    let count = if sessions == 0 { 1009 } else { sessions };
    let mut mask = vec![false; count];
    mask[..(count as f64 * share).floor() as usize].fill(true);
    mask.shuffle(&mut StdRng::seed_from_u64(75_000));
    mask
}

#[derive(Default)]
struct Delivery {
    last: u64,
    completed: u64,
}

impl Delivery {
    fn record(&mut self, sequence: u64, lag_ms: i64, progress: &Progress) {
        if sequence <= self.last {
            progress.duplicates.fetch_add(1, Ordering::Relaxed);
            return;
        }
        progress
            .missing
            .fetch_add((sequence - self.last - 1) as usize, Ordering::Relaxed);
        self.last = sequence;
        // A bounded histogram per driver, independent of event volume.
        *progress
            .lags
            .lock()
            .entry(lag_ms.clamp(0, 60_001) as u32)
            .or_default() += 1;
        if lag_ms < -1000 {
            progress.stream_error("clock");
        }
    }
}

impl Progress {
    fn delivery_report(&self) -> Value {
        let lags = self.lags.lock();
        let count: usize = lags.values().sum();
        let mut seen = 0;
        let p99 = lags.iter().find_map(|(ms, n)| {
            seen += n;
            (seen >= (count * 99).div_ceil(100)).then_some(*ms)
        });
        json!({
            "events": count,
            "p99_ms": p99,
            "duplicates": self.duplicates.load(Ordering::Relaxed),
            "missing": self.missing.load(Ordering::Relaxed),
            "finished_sessions": self.delivered.load(Ordering::Relaxed),
        })
    }
}

/// Follow through the last durable completion, including reconnects.
fn follow(
    client: &Client,
    id: &str,
    turns: u64,
    progress: Arc<Progress>,
) -> tokio::task::JoinHandle<()> {
    // Start on a distributed gateway, then rotate locally. Sharing the global
    // round robin between retries can repeatedly select the dead gateway.
    let gateways = client.gateways.clone();
    let mut index = client.next.fetch_add(1, Ordering::Relaxed) % gateways.len();
    let path = format!("/v1/sessions/{id}/sse");
    let http = client.http.clone();
    let token = client.token.clone();
    tokio::spawn(async move {
        let mut cursor = None;
        let mut delivery = Delivery::default();
        loop {
            let mut request = http.get(format!("{}{path}", gateways[index]));
            index = (index + 1) % gateways.len();
            if let Some(ref event_id) = cursor {
                request = request.query(&[("since_id", event_id)]);
            } else {
                request = request.query(&[("after_sequence", 0)]);
            }
            if let Some(source) = &token {
                match source.get().await {
                    Ok(token) => {
                        request = request.header(everruns_agentd::org_token::HEADER, &*token)
                    }
                    Err(_) => {
                        progress.stream_error("token");
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                }
            }
            match request.send().await {
                Ok(response) if response.status().is_success() => {
                    // An HTTP chunk may split an event or contain several.
                    // Only durable events advance the gateway replay cursor.
                    let mut frames = everruns_contracts::event_stream_bytes::skip_byte_order_mark(
                        response.bytes_stream(),
                    )
                    .eventsource();
                    loop {
                        match frames.next().await {
                            Some(Ok(frame)) => match frame.event.as_str() {
                                "connected" => continue,
                                "disconnecting" => break,
                                _ => {
                                    // SSE inherits the last ID on transient frames.
                                    // Only a durable event has its own sequence.
                                    let Ok(event) = serde_json::from_str::<Value>(&frame.data)
                                    else {
                                        progress.stream_error("invalid_event");
                                        continue;
                                    };
                                    if let Some(sequence) = event["sequence"].as_u64() {
                                        let ts = event["ts"].as_str().and_then(|t| {
                                            chrono::DateTime::parse_from_rfc3339(t).ok()
                                        });
                                        let Some(ts) = ts else {
                                            progress.stream_error("timestamp");
                                            continue;
                                        };
                                        if frame.id.is_empty()
                                            || event["id"].as_str() != Some(&frame.id)
                                        {
                                            progress.stream_error("event_id");
                                            continue;
                                        }
                                        let lag = chrono::Utc::now().timestamp_millis()
                                            - ts.timestamp_millis();
                                        let fresh = sequence > delivery.last;
                                        delivery.record(sequence, lag, &progress);
                                        if fresh {
                                            cursor = Some(frame.id);
                                            if frame.event == "turn.completed" {
                                                delivery.completed += 1;
                                                if delivery.completed == turns {
                                                    progress
                                                        .streamed
                                                        .fetch_add(1, Ordering::Relaxed);
                                                    progress
                                                        .delivered
                                                        .fetch_add(1, Ordering::Relaxed);
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                    progress.streamed.fetch_add(1, Ordering::Relaxed);
                                }
                            },
                            end => {
                                progress.stream_error(if end.is_none() { "eof" } else { "body" });
                                break;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Ok(response) => {
                    let status = response.status();
                    // Never put response bodies, event ids or session ids into labels.
                    let reason = if matches!(status.as_u16(), 404 | 503) {
                        tokio::time::timeout(
                            Duration::from_secs(2),
                            everruns_contracts::http_body::capped_text(response, 96),
                        )
                        .await
                        .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    progress.stream_error(stream_failure(&status, &reason));
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(e) => {
                    progress.stream_error(if e.is_connect() {
                        "connect"
                    } else if e.is_timeout() {
                        "timeout"
                    } else {
                        "request"
                    });
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    })
}

fn stream_failure<'a>(status: &'a reqwest::StatusCode, reason: &str) -> &'a str {
    match status.as_u16() {
        404 if reason.starts_with("unknown since_id ") => "404_cursor",
        404 if reason.starts_with("no session ") || reason == "session not found" => "404_session",
        404 if reason.starts_with("session ") && reason.ends_with(" not found") => "404_placement",
        503 if reason.starts_with("cursor lookup timed out") => "503_cursor",
        _ => status.as_str(),
    }
}

async fn sleep_until(at: Instant) {
    tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
}

enum Timing {
    Think(f64),
    Fixed(Pace),
}

struct Pace {
    start: Instant,
    interval: f64,
    phase: f64,
}

impl Pace {
    // A late turn cannot fill a previous slot just because the entire
    // hour has not ended. Keep a single outstanding input per session.
    fn deadline(&self, turn: u64) -> Instant {
        let intervals = if turn <= 11 {
            (turn - 1) as f64
        } else {
            10.0 + (turn - 11) as f64 / 3.0
        };
        self.start + Duration::from_secs_f64(intervals * self.interval)
    }

    fn due(&self, turn: u64) -> Instant {
        let intervals = if turn <= 11 {
            (turn - 2) as f64 + self.phase
        } else {
            10.0 + ((turn - 12) as f64 + self.phase) / 3.0
        };
        self.start + Duration::from_secs_f64(intervals * self.interval)
    }
}

async fn drive_session(
    client: Arc<Client>,
    id: String,
    turns: u64,
    scenario: String,
    timing: Timing,
    streaming: bool,
    progress: Arc<Progress>,
) -> anyhow::Result<SessionRun> {
    if streaming {
        *progress
            .stream_scenarios
            .lock()
            .entry(scenario.clone())
            .or_default() += 1;
    }
    let stream = streaming.then(|| follow(&client, &id, turns, progress.clone()));
    let run = run_turns(&client, &id, turns, &scenario, timing, &progress).await;
    if let Some(mut stream) = stream {
        // The wait endpoint may finish before the last SSE event arrives.
        if run.is_ok() {
            match tokio::time::timeout(Duration::from_secs(10), &mut stream).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => progress.stream_error("task"),
                Err(_) => progress.stream_error("drain"),
            }
        }
        stream.abort();
    }
    if run.is_err() {
        *progress
            .failed_scenarios
            .lock()
            .entry(scenario.clone())
            .or_default() += 1;
    }
    let (admits, turn_latency) = run?;
    anyhow::Ok((admits, turn_latency, scenario))
}

// These sessions issue one input at a time. A later outcome cannot
// establish what happened to the specific turn we are waiting for.
fn wait_complete(view: &Value, turn: u64) -> anyhow::Result<bool> {
    let ended = view["turns_completed"].as_u64().unwrap_or(0);
    if ended < turn {
        return Ok(false);
    }
    anyhow::ensure!(
        ended == turn,
        "unexpected outcome count {ended} for turn {turn}"
    );
    anyhow::ensure!(
        view["last_turn_succeeded"] == true,
        "turn {turn} failed, was cancelled or has no verified outcome"
    );
    Ok(true)
}

async fn run_turns(
    client: &Client,
    id: &str,
    turns: u64,
    scenario: &str,
    timing: Timing,
    progress: &Progress,
) -> anyhow::Result<(Vec<u128>, Vec<u128>)> {
    let mut admits = Vec::new();
    let mut turn_latency = Vec::new();
    for turn in 1..=turns {
        if turn > 1 {
            match &timing {
                Timing::Think(think) => tokio::time::sleep(exponential(*think)).await,
                Timing::Fixed(pace) => {
                    sleep_until(pace.due(turn)).await;
                    let on_time = Instant::now() < pace.deadline(turn);
                    if turn <= 11 && on_time {
                        progress.steady.fetch_add(1, Ordering::Relaxed);
                    } else if turn > 11 && on_time {
                        progress.peak.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        let at = Instant::now();
        let message_id = format!("message_{}", uuid_hex());
        client
            .send(
                "POST",
                &format!("/v1/sessions/{id}/messages"),
                Some(&json!({
                    "text": text(scenario, turn, turns, client.message_bytes),
                    "id": message_id
                })),
            )
            .await?;
        admits.push(at.elapsed().as_micros());
        progress.running.fetch_add(1, Ordering::Relaxed);
        progress.waiting.lock().insert(id.to_string(), (turn, at));
        let waited = async {
            loop {
                let asked = Instant::now();
                let view = match client
                    .send("GET", &format!("/v1/sessions/{id}/wait?turns={turn}"), None)
                    .await
                {
                    Ok(view) => view,
                    Err(error) if is_timeout(&error) => {
                        progress.slow_waits.fetch_add(1, Ordering::Relaxed);
                        progress
                            .slow_wait_max_ms
                            .fetch_max(asked.elapsed().as_millis() as u64, Ordering::Relaxed);
                        serde_json::Value::Null
                    }
                    Err(error) => return Err(error),
                };
                if wait_complete(&view, turn)? {
                    return anyhow::Ok(());
                }
                if at.elapsed() >= TURN_LIMIT {
                    anyhow::bail!(
                        "{id} turn {turn} did not finish in {}s",
                        TURN_LIMIT.as_secs()
                    );
                }
            }
        }
        .await;
        progress.running.fetch_sub(1, Ordering::Relaxed);
        progress.waiting.lock().remove(id);
        waited?;
        if let Timing::Fixed(pace) = &timing {
            let now = Instant::now();
            if now >= pace.start && now < pace.deadline(11) {
                progress.steady_completed.fetch_add(1, Ordering::Relaxed);
            } else if now >= pace.deadline(11) && now < pace.deadline(16) {
                progress.peak_completed.fetch_add(1, Ordering::Relaxed);
            }
        }
        progress.turns.fetch_add(1, Ordering::Relaxed);
        turn_latency.push(at.elapsed().as_micros());
    }
    anyhow::Ok((admits, turn_latency))
}

#[derive(Default)]
struct Progress {
    sessions: AtomicUsize,
    running: AtomicUsize,
    turns: AtomicUsize,
    steady: AtomicUsize,
    peak: AtomicUsize,
    stream_scenarios: parking_lot::Mutex<BTreeMap<String, usize>>,
    failed_scenarios: parking_lot::Mutex<BTreeMap<String, usize>>,
    steady_completed: AtomicUsize,
    peak_completed: AtomicUsize,
    /// SSE events read by sessions holding their stream (`--stream`).
    streamed: AtomicUsize,
    lags: parking_lot::Mutex<BTreeMap<u32, usize>>,
    duplicates: AtomicUsize,
    missing: AtomicUsize,
    delivered: AtomicUsize,
    stream_errors: AtomicUsize,
    /// Failed stream requests by HTTP status or error kind, to tell a
    /// shard's refusal from a dropped connection.
    stream_error_kinds: parking_lot::Mutex<BTreeMap<String, usize>>,
    /// Turns sent and not yet finished: session -> (turn, sent at).
    waiting: parking_lot::Mutex<HashMap<String, (u64, Instant)>>,
    /// How long each open-loop session create took, microseconds: the
    /// ramp's latency (75k verifier B3).
    creates: parking_lot::Mutex<Vec<u128>>,
    /// Long polls on a turn that timed out on the client, and the longest
    /// such wait in milliseconds (see [`is_timeout`]).
    slow_waits: AtomicUsize,
    slow_wait_max_ms: std::sync::atomic::AtomicU64,
}

/// Whether `error` is a request that timed out on this side.
///
/// Decision (G1 on the Mac mini, 2026-11-29): a long poll on a turn
/// (`/wait`) that a CPU-saturated node answered after the client's 60 s
/// failed its whole session, though the turn was still running and
/// finished: 1,157 of 25,000 sessions "errored" that way. A wait that
/// times out is "not yet": the turn is polled again, and only
/// [`TURN_LIMIT`] ends it. Such waits are counted and reported, not hidden.
fn is_timeout(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_timeout)
            || e.downcast_ref::<NotYet>().is_some()
    })
}

/// The gateway's "not done yet" answer to a wait that ran out of time
/// (504, `gateway.rs` `WAIT_NOT_YET`).
#[derive(Debug)]
struct NotYet(String);

impl std::fmt::Display for NotYet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not done yet: {}", self.0)
    }
}

impl std::error::Error for NotYet {}

impl Progress {
    fn stream_error(&self, kind: &str) {
        self.stream_errors.fetch_add(1, Ordering::Relaxed);
        *self
            .stream_error_kinds
            .lock()
            .entry(kind.to_string())
            .or_default() += 1;
    }
}

/// A turn waiting longer than this is named in the progress output.
///
/// Decision: load run 43713374157 ended with one turn that never finished
/// and a driver that waited on it for good, without saying which; the run
/// kept no executor logs, so the session could not be traced afterwards.
/// Naming it while the fleet still runs lets the run inspect it.
const STALLED: Duration = Duration::from_secs(600);

/// A turn not finished after this counts as an error, so one lost turn
/// cannot hold a run open for good (run 4's slowest finished turn took
/// 20 minutes behind its backlog).
const TURN_LIMIT: Duration = Duration::from_secs(3600);

/// Turns waiting longer than [`STALLED`], oldest first: (session, turn, secs).
fn stalled(progress: &Progress) -> Vec<(String, u64, u64)> {
    let mut out: Vec<(String, u64, u64)> = progress
        .waiting
        .lock()
        .iter()
        .filter(|(_, (_, at))| at.elapsed() >= STALLED)
        .map(|(id, (turn, at))| (id.clone(), *turn, at.elapsed().as_secs()))
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.2));
    out
}

/// Print progress every 10 s to stderr, for long runs.
fn report_progress(
    progress: Arc<Progress>,
    client: Arc<Client>,
    started: Instant,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.tick().await;
        let mut last = 0;
        loop {
            tick.tick().await;
            let turns = progress.turns.load(Ordering::Relaxed);
            eprintln!(
                "{:>6.0}s  sessions {:>6}  turns running {:>5}  turns done {:>7}  ({:.1}/s)  shed {}  stream errors {}",
                started.elapsed().as_secs_f64(),
                progress.sessions.load(Ordering::Relaxed),
                progress.running.load(Ordering::Relaxed),
                turns,
                (turns - last) as f64 / 10.0,
                client.shed.load(Ordering::Relaxed),
                progress.stream_errors.load(Ordering::Relaxed),
            );
            for (id, turn, secs) in stalled(&progress).into_iter().take(5) {
                eprintln!("stalled {id} turn {turn} waiting {secs}s");
            }
            last = turns;
        }
    })
}

async fn load(
    gateways: String,
    agent: String,
    shape: Shape,
    sessions_file: Option<PathBuf>,
    persistent: bool,
    scenarios: Vec<String>,
    token: Option<Arc<OrgToken>>,
) -> anyhow::Result<()> {
    let mut client = client(&gateways, persistent, token);
    if let Some(c) = Arc::get_mut(&mut client) {
        c.message_bytes = shape.message_bytes;
    }
    let plans = Plans::new(&agent, scenarios)?;
    let progress = Arc::new(Progress::default());
    let Shape {
        sessions,
        turns,
        concurrency,
        rate,
        duration,
        think,
        steady_interval,
        stream: stream_share,
        bursts,
        message_bytes: _,
    } = shape;

    anyhow::ensure!(
        (0.0..=1.0).contains(&stream_share),
        "--stream must be in [0,1]"
    );
    let sample = stream_sample(sessions, stream_share);
    if let Some(interval) = steady_interval {
        anyhow::ensure!(
            rate > 0.0
                && duration.is_finite()
                && duration > 0.0
                && duration <= 86400.0
                && sessions > 0
                && turns == 16
                && bursts.is_empty()
                && think == 0.0
                && interval.is_finite()
                && interval > 0.0
                && interval <= 3600.0,
            "--steady-interval needs a bounded ramp, --turns 16, no bursts and zero think time"
        );
    }
    let started;
    let create_secs;
    let ids: Vec<String>;
    let results: Vec<anyhow::Result<SessionRun>>;
    if rate > 0.0 {
        // Open loop: sessions arrive on their own clock, whether or not the
        // fleet keeps up, the way users do.
        started = Instant::now();
        let ticker = report_progress(progress.clone(), client.clone(), started);
        let mut tasks = tokio::task::JoinSet::new();
        let mut created = Vec::new();
        let mut i = 0;
        let mut bursts = bursts.into_iter().peekable();
        while started.elapsed().as_secs_f64() < duration && (sessions == 0 || i < sessions) {
            // A qualification run must offer the complete population. Sleeping
            // after every create otherwise accumulates timer drift over 25k arrivals.
            if steady_interval.is_some() {
                sleep_until(
                    started + Duration::from_secs_f64(duration * i as f64 / sessions as f64),
                )
                .await;
            } else {
                tokio::time::sleep(exponential(1.0 / rate)).await;
            }
            // One arrival, plus every burst now due.
            let mut arriving = 1;
            while let Some((_, n)) =
                bursts.next_if(|(at, _)| *at <= started.elapsed().as_secs_f64())
            {
                eprintln!("burst: {n} sessions at once");
                arriving += n;
            }
            for _ in 0..arriving {
                let (client, progress) = (client.clone(), progress.clone());
                let (agent, scenario) = plans.get(i);
                let (tx, rx) = tokio::sync::oneshot::channel();
                created.push(rx);
                let streaming = sample[i % sample.len()];
                tasks.spawn(async move {
                    let asked = Instant::now();
                    let id = create(&client, &agent).await;
                    if id.is_ok() {
                        progress.creates.lock().push(asked.elapsed().as_micros());
                    }
                    let _ = tx.send(id.as_ref().ok().cloned());
                    progress.sessions.fetch_add(1, Ordering::Relaxed);
                    let timing = match steady_interval {
                        Some(interval) => Timing::Fixed(Pace {
                            start: started + Duration::from_secs_f64(duration),
                            interval,
                            phase: (i as f64 + 0.5) / sessions as f64,
                        }),
                        None => Timing::Think(think),
                    };
                    drive_session(client, id?, turns, scenario, timing, streaming, progress).await
                });
                i += 1;
            }
        }
        create_secs = started.elapsed().as_secs_f64();
        results = tasks.join_all().await;
        ticker.abort();
        let mut out = Vec::new();
        for rx in created {
            if let Ok(Some(id)) = rx.await {
                out.push(id);
            }
        }
        ids = out;
        if let Some(path) = &sessions_file {
            std::fs::write(path, ids.join("\n"))?;
        }
    } else {
        let created = Instant::now();
        ids = stream::iter(0..sessions)
            .map(|i| {
                let client = client.clone();
                let (agent, _) = plans.get(i);
                async move { create(&client, &agent).await }
            })
            // In order: session `i` must be the one created with plan `i`.
            .buffered(concurrency)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<_, _>>()?;
        create_secs = created.elapsed().as_secs_f64();
        if let Some(path) = &sessions_file {
            std::fs::write(path, ids.join("\n"))?;
        }
        progress.sessions.store(ids.len(), Ordering::Relaxed);
        started = Instant::now();
        let ticker = report_progress(progress.clone(), client.clone(), started);
        results = stream::iter(ids.clone().into_iter().enumerate())
            .map(|(i, id)| {
                let run = drive_session(
                    client.clone(),
                    id.clone(),
                    turns,
                    plans.get(i).1,
                    Timing::Think(think),
                    sample[i % sample.len()],
                    progress.clone(),
                );
                // Each failed session, when it failed: the report keeps only
                // the first five texts, and none of their times (G1 on the
                // Mac mini, 2026-11-29: 1,157 failed sessions, no way to tell
                // the ramp from the steady state).
                async move {
                    let result = run.await;
                    if let Err(error) = &result {
                        eprintln!(
                            "{:.0}s session {id} failed: {error:#}",
                            started.elapsed().as_secs_f64()
                        );
                    }
                    result
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;
        ticker.abort();
    }
    let wall = started.elapsed().as_secs_f64();
    let mut admits = Vec::new();
    let mut latencies = Vec::new();
    let mut errors = Vec::new();
    let mut by_scenario: HashMap<String, Vec<u128>> = HashMap::new();
    // Turn latency by how far into its session the turn is (tenths), to see
    // whether turns slow down as sessions grow.
    let mut by_tenth: Vec<Vec<u128>> = vec![Vec::new(); 10];
    for result in results {
        match result {
            Ok((a, l, scenario)) => {
                for (i, latency) in l.iter().enumerate() {
                    by_tenth[(i * 10 / l.len().max(1)).min(9)].push(*latency);
                }
                admits.extend(a);
                if !scenario.is_empty() {
                    by_scenario.entry(scenario).or_default().extend(&l);
                }
                latencies.extend(l);
            }
            Err(error) => errors.push(error.to_string()),
        }
    }
    let shards = client
        .send("GET", "/v1/shards", None)
        .await
        .unwrap_or(Value::Null);
    let stream_scenarios = progress.stream_scenarios.lock().clone();
    let report = json!({
        "sessions": ids.len(),
        "turns_per_session": turns,
        "rate": rate,
        "think_secs": think,
        "agent": if agent.starts_with('@') { "custom" } else { agent.as_str() },
        "ramp_secs": duration,
        "steady_interval": steady_interval,
        "steady_offered": progress.steady.load(Ordering::Relaxed),
        "peak_offered": progress.peak.load(Ordering::Relaxed),
        "stream_delivery": progress.delivery_report(),
        "streaming_sessions": stream_scenarios.values().sum::<usize>(),
        "stream_scenarios": stream_scenarios,
        "failed_scenarios": *progress.failed_scenarios.lock(),
        "steady_completed": progress.steady_completed.load(Ordering::Relaxed),
        "peak_completed": progress.peak_completed.load(Ordering::Relaxed),
        "streamed_events": progress.streamed.load(Ordering::Relaxed),
        "stream_errors": progress.stream_errors.load(Ordering::Relaxed),
        "stream_error_kinds": *progress.stream_error_kinds.lock(),
        "stalled": stalled(&progress)
            .into_iter()
            .map(|(id, turn, secs)| json!({ "session": id, "turn": turn, "waiting_secs": secs }))
            .collect::<Vec<_>>(),
        "turns_completed": latencies.len(),
        "successful_turns": progress.turns.load(Ordering::Relaxed),
        "shed": client.shed.load(Ordering::Relaxed),
        "slow_waits": progress.slow_waits.load(Ordering::Relaxed),
        "slow_wait_max_ms": progress.slow_wait_max_ms.load(Ordering::Relaxed),
        "errors": errors.len(),
        "first_errors": errors.iter().take(5).collect::<Vec<_>>(),
        "create_secs": create_secs,
        // Open loop: sessions created a second over the arrival window, and
        // how long a create took (75k verifier B3).
        "created_per_sec": if rate > 0.0 { ids.len() as f64 / create_secs.max(f64::EPSILON) } else { 0.0 },
        "create": summary(std::mem::take(&mut *progress.creates.lock())),
        "wall_secs": wall,
        "turns_per_sec": latencies.len() as f64 / wall,
        "admit": summary(admits),
        "turn": summary(latencies),
        "turn_p50_ms_by_tenth": by_tenth
            .into_iter()
            .map(|mut samples| {
                samples.sort_unstable();
                percentile(&samples, 0.5) as f64 / 1000.0
            })
            .collect::<Vec<_>>(),
        "scenarios": by_scenario
            .into_iter()
            .map(|(name, samples)| (name, summary(samples)))
            .collect::<serde_json::Map<_, _>>(),
        "shards": shards,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// Every `session_<32 hex>` id in `text`.
fn session_ids(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("session_") {
        let candidate = &rest[at..];
        let hex = &candidate["session_".len()..];
        if hex.len() >= 32 && hex[..32].bytes().all(|b| b.is_ascii_hexdigit()) {
            out.push(candidate[..40].to_string());
        }
        rest = &rest[at + "session_".len()..];
    }
    out
}

fn uuid_hex() -> String {
    format!("{:032x}", rand::random::<u128>())
}

async fn check(
    gateways: String,
    sessions_file: PathBuf,
    turns: u64,
    ledger: Option<PathBuf>,
    token: Option<Arc<OrgToken>>,
) -> anyhow::Result<()> {
    let client = client(&gateways, true, token);
    let ids: Vec<String> = std::fs::read_to_string(&sessions_file)?
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let mut executions: HashMap<String, usize> = HashMap::new();
    if let Some(ledger) = &ledger {
        for line in std::fs::read_to_string(ledger).unwrap_or_default().lines() {
            *executions.entry(line.to_string()).or_default() += 1;
        }
    }
    let mut failures = Vec::new();
    let mut totals = json!({ "sessions": ids.len(), "events": 0, "tool_started": 0, "tool_executions": 0, "interrupted": 0, "resumed_turns": 0 });
    for id in &ids {
        let view = client
            .send(
                "GET",
                &format!("/v1/sessions/{id}/wait?turns={turns}&timeout_ms=60000"),
                None,
            )
            .await?;
        let events = client
            .send("GET", &format!("/v1/sessions/{id}/events"), None)
            .await?;
        let events = events["data"].as_array().cloned().unwrap_or_default();
        let mut problems = Vec::new();
        if view["turns_completed"].as_u64() != Some(turns) {
            problems.push(format!(
                "turns_completed {} != {turns}",
                view["turns_completed"]
            ));
        }
        let mut seen = HashSet::new();
        for (i, event) in events.iter().enumerate() {
            if event["sequence"].as_i64() != Some(i as i64 + 1) {
                problems.push(format!("sequence gap at {i}: {}", event["sequence"]));
                break;
            }
            if !seen.insert(event["id"].as_str().unwrap_or_default().to_string()) {
                problems.push(format!("duplicate event id {}", event["id"]));
            }
        }
        let count = |t: &str| events.iter().filter(|e| e["type"] == t).count();
        let inputs = count("input.message");
        let completed = count("turn.completed");
        let started = count("turn.started");
        let tool_started = count("tool.started");
        if inputs as u64 != turns {
            problems.push(format!("{inputs} input.message events, expected {turns}"));
        }
        if completed as u64 != turns {
            problems.push(format!(
                "{completed} turn.completed events, expected {turns}"
            ));
        }
        if started != completed {
            problems.push(format!(
                "{started} turn.started vs {completed} turn.completed"
            ));
        }
        let executed = executions.get(id).copied().unwrap_or(0);
        if ledger.is_some() && executed > tool_started {
            problems.push(format!(
                "tool ran {executed} times but only {tool_started} tool.started"
            ));
        }
        let interrupted = events
            .iter()
            .filter(|e| e["type"] == "tool.completed" && e.to_string().contains("interrupted"))
            .count();
        totals["events"] = json!(totals["events"].as_u64().unwrap_or(0) + events.len() as u64);
        totals["tool_started"] =
            json!(totals["tool_started"].as_u64().unwrap_or(0) + tool_started as u64);
        totals["tool_executions"] =
            json!(totals["tool_executions"].as_u64().unwrap_or(0) + executed as u64);
        totals["interrupted"] =
            json!(totals["interrupted"].as_u64().unwrap_or(0) + interrupted as u64);
        // Members a lead handed work to: each must have run exactly one turn
        // for its one input, however often the lead's call was retried.
        let members: HashSet<String> = events
            .iter()
            .filter(|e| e["type"] == "tool.completed")
            .flat_map(|e| session_ids(&e.to_string()))
            .filter(|member| member != id)
            .collect();
        for member in &members {
            let events = client
                .send("GET", &format!("/v1/sessions/{member}/events"), None)
                .await?;
            let events = events["data"].as_array().cloned().unwrap_or_default();
            let count = |t: &str| events.iter().filter(|e| e["type"] == t).count();
            let tool_started = count("tool.started");
            if count("input.message") != 1 || count("turn.completed") != 1 {
                problems.push(format!(
                    "member {member}: {} inputs, {} turns",
                    count("input.message"),
                    count("turn.completed")
                ));
            }
            let executed = executions.get(member).copied().unwrap_or(0);
            if ledger.is_some() && executed > tool_started {
                problems.push(format!(
                    "member {member}: tool ran {executed} times but only {tool_started} tool.started"
                ));
            }
            totals["tool_executions"] =
                json!(totals["tool_executions"].as_u64().unwrap_or(0) + executed as u64);
        }
        totals["members"] = json!(totals["members"].as_u64().unwrap_or(0) + members.len() as u64);
        if !problems.is_empty() {
            failures.push(json!({ "session": id, "problems": problems }));
        }
    }
    let report = json!({ "ok": failures.is_empty(), "totals": totals, "failures": failures.iter().take(20).collect::<Vec<_>>(), "failed_sessions": failures.len() });
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !failures.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "drive/tests.rs"]
mod tests;
