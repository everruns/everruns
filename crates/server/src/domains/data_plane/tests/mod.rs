//! The control plane's side of /dp/v1 on a real database, against a stub
//! data plane that answers config the way a shard does.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::routing::put;
use axum::{Json, Router};
use everruns_contracts::dataplane::{
    AllowanceRequest, ConfigAck, ConfigChange, ConfigUpdate, FeedBatch, FeedRecord,
    GrantSettlement, Record,
};
use everruns_contracts::dataplane_seal as seal;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::*;
use crate::domains::budgets::BudgetService;

const ORG: i64 = 2;

/// What the stub data plane saw.
#[derive(Default)]
struct Seen {
    reads: std::collections::HashMap<String, Value>,
    enabled: Vec<dp::OrgEnable>,
    updates: Vec<(Instant, ConfigUpdate)>,
    applied: u64,
    epoch: u64,
    /// Answer the next incremental update with NEED_FULL_SNAPSHOT.
    want_full: bool,
    /// Sessions created: (org, body), with the config version applied then.
    sessions: Vec<(String, Value, u64)>,
    /// Messages the control plane admitted: (org, session, body).
    messages: Vec<(String, String, Value)>,
    /// Other session commands: (session, command, body).
    commands: Vec<(String, String, Value)>,
    /// A session's files as its shard's `snapshot` answers them.
    files: std::collections::HashMap<String, Vec<Value>>,
    /// Refuse a `snapshot` as too large, as a shard does past its limit.
    snapshot_refused: bool,
    /// A session's SQL databases on its shard: (name, SQLite file).
    databases: std::collections::HashMap<String, Vec<(String, Vec<u8>)>>,
    /// Session checks asked: the create bodies.
    checks: Vec<Value>,
    /// Refuse every session check with this reason (HTTP 400).
    check_refused: Option<String>,
    /// Refuse every session create (HTTP 503).
    create_refused: bool,
    /// Hold each session create this long before answering.
    create_delay: Option<std::time::Duration>,
    /// Answer this many messages "session not found" (HTTP 404), as a
    /// gateway does for a session its shard has not created yet.
    unknown_session_answers: u32,
}

type Stub = Arc<Mutex<Seen>>;

async fn stub() -> (String, Stub) {
    let seen: Stub = Default::default();
    async fn enable(State(seen): State<Stub>, Json(body): Json<dp::OrgEnable>) -> Json<Value> {
        let id = body.command_id.clone();
        seen.lock().enabled.push(body);
        Json(json!({ "command_id": id, "accepted": true }))
    }
    async fn config(
        State(seen): State<Stub>,
        Path((_org, _epoch, _version)): Path<(String, u64, u64)>,
        Json(update): Json<ConfigUpdate>,
    ) -> Json<ConfigAck> {
        let mut seen = seen.lock();
        seen.updates.push((Instant::now(), update.clone()));
        let full = update.base_version == 0;
        if update.epoch < seen.epoch {
            return Json(ConfigAck::StaleEpoch { epoch: seen.epoch });
        }
        if !full
            && (seen.want_full || update.base_version != seen.applied || update.epoch > seen.epoch)
        {
            seen.want_full = false;
            return Json(ConfigAck::NeedFullSnapshot {
                applied_version: seen.applied,
            });
        }
        seen.epoch = update.epoch;
        seen.applied = update.version;
        Json(ConfigAck::Ok {
            applied_version: update.version,
        })
    }
    async fn session(
        State(seen): State<Stub>,
        Path(org): Path<String>,
        Json(body): Json<Value>,
    ) -> (axum::http::StatusCode, Json<Value>) {
        let delay = seen.lock().create_delay;
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let mut seen = seen.lock();
        if seen.create_refused {
            return (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "shard unavailable" })),
            );
        }
        let applied = seen.applied;
        seen.sessions.push((org, body.clone(), applied));
        (
            axum::http::StatusCode::CREATED,
            Json(json!({ "id": body["id"] })),
        )
    }
    async fn check(
        State(seen): State<Stub>,
        Path(_org): Path<String>,
        Json(body): Json<Value>,
    ) -> (axum::http::StatusCode, String) {
        let mut seen = seen.lock();
        seen.checks.push(body);
        match &seen.check_refused {
            Some(reason) => (axum::http::StatusCode::BAD_REQUEST, reason.clone()),
            None => (axum::http::StatusCode::NO_CONTENT, String::new()),
        }
    }
    async fn message(
        State(seen): State<Stub>,
        Path((org, session)): Path<(String, String)>,
        Json(body): Json<Value>,
    ) -> (axum::http::StatusCode, Json<Value>) {
        let mut seen = seen.lock();
        if seen.unknown_session_answers > 0 {
            seen.unknown_session_answers -= 1;
            return (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({ "error": "session not found" })),
            );
        }
        seen.messages.push((org, session, body.clone()));
        (
            axum::http::StatusCode::OK,
            Json(json!({ "id": body["id"], "status": "accepted" })),
        )
    }
    /// A session command, answered as a shard answers it.
    async fn command(
        State(seen): State<Stub>,
        Path((_org, session, command)): Path<(String, String, String)>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        let mut seen = seen.lock();
        let first_seed = command == "seed"
            && !seen
                .commands
                .iter()
                .any(|(s, c, _)| s == &session && c == "seed");
        seen.commands
            .push((session.clone(), command.clone(), body.clone()));
        let files = seen.files.get(&session).cloned().unwrap_or_default();
        Json(match (command.as_str(), body["op"].as_str()) {
            ("seed", _) => json!({ "seeded": first_seed }),
            ("definition", _) => json!({ "next_turn": true }),
            ("fs", Some("snapshot")) if seen.snapshot_refused => {
                json!({ "result": "failed", "status": 413, "message": "too large" })
            }
            ("fs", Some("snapshot")) => {
                json!({ "result": "done", "value": { "files": files } })
            }
            ("fs", Some("get")) => {
                let mut data: Vec<Value> = files
                    .iter()
                    .map(|f| {
                        json!({ "path": f["path"], "is_directory": false, "is_readonly": f["readonly"] })
                    })
                    .collect();
                data.push(json!({ "path": "/dir", "is_directory": true, "is_readonly": false }));
                json!({ "result": "done", "value": { "data": data } })
            }
            ("fs", Some("raw")) => match files.iter().find(|f| f["path"] == body["path"]) {
                Some(f) => json!({ "result": "done", "value": {
                    "name": "", "encoding": f["encoding"], "content": f["content"],
                }}),
                None => json!({ "result": "failed", "status": 404, "message": "File not found" }),
            },
            ("fs", _) => json!({ "result": "ok" }),
            ("sqldb", Some(op)) => sqldb(&mut seen, &session, op, &body),
            _ => json!(true),
        })
    }
    async fn read(
        State(seen): State<Stub>,
        Path((_org, _session, read)): Path<(String, String, String)>,
    ) -> Json<Value> {
        Json(seen.lock().reads.get(&read).cloned().unwrap_or(Value::Null))
    }
    let app = Router::new()
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/messages",
            axum::routing::post(message),
        )
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/{command}",
            axum::routing::post(command).get(read),
        )
        .route("/dp/v1/orgs/{org}", put(enable))
        .route("/dp/v1/orgs/{org}/config/{epoch}/{version}", put(config))
        .route("/dp/v1/orgs/{org}/sessions", axum::routing::post(session))
        .route(
            "/dp/v1/orgs/{org}/session-checks",
            axum::routing::post(check),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, seen)
}

/// A shard's `sqldb` session command over the stub's databases.
fn sqldb(seen: &mut Seen, session: &str, op: &str, body: &Value) -> Value {
    use base64::Engine as _;
    let databases = seen.databases.entry(session.to_owned()).or_default();
    let name = body["name"].as_str().unwrap_or_default().to_owned();
    let shown = |name: &str, file: &[u8]| {
        json!({
            "name": name, "size_bytes": file.len(), "page_count": file.len() / 4096,
            "created_at": "2026-11-20T00:00:00Z", "updated_at": "2026-11-20T00:00:00Z",
        })
    };
    let found = databases.iter().position(|(n, _)| *n == name);
    let missing = json!({ "result": "failed", "status": 404, "message": "Database not found" });
    let value = match (op, found) {
        ("list", _) => json!({
            "data": databases.iter().map(|(n, f)| shown(n, f)).collect::<Vec<_>>(),
        }),
        ("import", _) => {
            let file = base64::engine::general_purpose::STANDARD
                .decode(body["file"].as_str().unwrap())
                .unwrap();
            let value = shown(&name, &file);
            databases.retain(|(n, _)| *n != name);
            databases.push((name, file));
            value
        }
        ("create", Some(_)) => {
            return json!({ "result": "failed", "status": 409, "message": "exists" });
        }
        ("create", None) => {
            databases.push((name.clone(), Vec::new()));
            shown(&name, &[])
        }
        ("get", Some(at)) => shown(&name, &databases[at].1),
        ("delete", Some(at)) => {
            databases.remove(at);
            json!({ "deleted": true })
        }
        ("schema", Some(at)) => {
            let file = &databases[at].1;
            let mut conn = rusqlite::Connection::open_in_memory().unwrap();
            if !file.is_empty() {
                conn.deserialize_read_exact("main", file.as_slice(), file.len(), true)
                    .unwrap();
            }
            let tables: Vec<String> = conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let tables: Vec<Value> = tables
                .into_iter()
                .map(|table| {
                    let rows: i64 = conn
                        .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
                            r.get(0)
                        })
                        .unwrap();
                    json!({ "name": table, "columns": [], "row_count": rows })
                })
                .collect();
            json!({ "database": name, "tables": tables })
        }
        _ => return missing,
    };
    json!({ "result": "done", "value": value })
}

fn test_encryption() -> Arc<crate::storage::EncryptionService> {
    Arc::new(
        crate::storage::EncryptionService::new(
            "kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            &[],
        )
        .unwrap(),
    )
}

async fn control_plane() -> (ControlPlane, Stub, seal::Key) {
    control_plane_on(StorageBackend::test_database()).await
}

/// [`control_plane`] on `db`.
async fn control_plane_on(db: StorageBackend) -> (ControlPlane, Stub, seal::Key) {
    let db = Arc::new(db);
    let dp_key = seal::random_key();
    let link = Link {
        token: None,
        dp_key: Some(dp_key),
    };
    let cp = ControlPlane::new(db, Some(test_encryption()), link);
    let (url, seen) = stub().await;
    cp.db
        .dp_upsert_data_plane("dp-1", &url, &url)
        .await
        .unwrap();
    enable_org(&cp, ORG, "dp-1").await.unwrap();
    (cp, seen, dp_key)
}

fn kinds(update: &ConfigUpdate) -> Vec<String> {
    update
        .changes
        .iter()
        .map(|c| c["kind"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn a_v1_org_has_no_data_plane() {
    let db = Arc::new(StorageBackend::test_database());
    let cp = ControlPlane::new(db, Some(test_encryption()), Link::default());
    assert!(for_org(&cp, 3).await.unwrap().id().is_none());
    // A v1 org's agents never reach the outbox.
    agent_published(&cp, "ak_x", 3, "r1").await.unwrap();
    assert!(cp.db.dp_items_live(3).await.unwrap().is_empty());
}

/// What a newly enabled org's full snapshot holds: its policy, then the
/// org settings it was enabled with (web search, tool approval, egress,
/// helper model catalog).
fn snapshot_kinds() -> [&'static str; 5] {
    [
        "Policy",
        "Connection",
        "Connection",
        "Connection",
        "Connection",
    ]
}

#[tokio::test]
async fn an_org_is_enabled_then_gets_its_config_once_and_in_order() {
    let (cp, seen, dp_key) = control_plane().await;
    let epoch = cp.db.dp_epoch().await.unwrap();
    assert_eq!(outbox::deliver_due(&cp).await.unwrap(), 1);
    let org = cp.db.dp_org(ORG).await.unwrap().unwrap();
    let snapshot = {
        let seen = seen.lock();
        assert_eq!(seen.enabled.len(), 1);
        // The data plane can open the data key with its own key.
        let enable = &seen.enabled[0];
        let key = seal::unwrap_data_key(
            &dp_key,
            &org_public(ORG),
            &enable.data_key_id,
            &enable.wrapped_data_key,
        )
        .unwrap();
        assert_eq!(key, cp.data_key(&org).unwrap());
        let (_, first) = &seen.updates[0];
        assert_eq!(
            first.base_version, 0,
            "the first delivery is a full snapshot"
        );
        assert_eq!(kinds(first), snapshot_kinds());
        first.version
    };
    assert_eq!(
        outbox::deliver_due(&cp).await.unwrap(),
        0,
        "nothing is behind"
    );

    // Two edits coalesce into one update with its base.
    put_secret(&cp, ORG, "github", b"ghp_1").await.unwrap();
    put_secret(&cp, ORG, "github", b"ghp_2").await.unwrap();
    outbox::deliver_due(&cp).await.unwrap();
    let (secret, version) = {
        let seen = seen.lock();
        let (_, update) = seen.updates.last().unwrap();
        assert_eq!(update.base_version, snapshot);
        assert_eq!(kinds(update), ["Secret"]);
        let ConfigChange::Secret(sealed) = ConfigChange::parse(&update.changes[0]).unwrap() else {
            panic!("a secret");
        };
        (sealed, update.version)
    };
    assert_eq!(secret.revision, 2);
    let org = cp.db.dp_org(ORG).await.unwrap().unwrap();
    let opened = seal::unseal(&cp.data_key(&org).unwrap(), &org_public(ORG), &secret).unwrap();
    assert_eq!(opened, b"ghp_2");

    // A removal is sent as one; a data plane that lost its place gets a
    // full snapshot of what is live.
    remove(&cp.db, ORG, "secret", "github").await.unwrap();
    seen.lock().want_full = true;
    outbox::deliver_due(&cp).await.unwrap();
    {
        let seen = seen.lock();
        let n = seen.updates.len();
        assert_eq!(seen.updates[n - 2].1.base_version, version);
        assert_eq!(kinds(&seen.updates[n - 2].1), ["Removal"]);
        assert_eq!(seen.updates[n - 1].1.base_version, 0);
        assert_eq!(kinds(&seen.updates[n - 1].1), snapshot_kinds());
    }

    // A new epoch (a restore) sends a full snapshot in it.
    let next = cp.db.dp_bump_epoch().await.unwrap();
    assert_eq!(next, epoch + 1);
    outbox::deliver_due(&cp).await.unwrap();
    let seen = seen.lock();
    let (_, last) = seen.updates.last().unwrap();
    assert_eq!((last.epoch, last.base_version), (next as u64, 0));
}

/// Renaming a data plane moves its orgs and summaries to the new id at the
/// same addresses and keeps the old row; a second run picks up what was
/// written for the old id since, and an unknown plane is refused.
#[tokio::test]
async fn a_data_plane_is_renamed_in_place() {
    let (cp, _seen, _) = control_plane().await;
    let summary = |session: &'static str, plane: &'static str| crate::storage::DpSessionSummary {
        session_id: session,
        org_id: ORG,
        data_plane_id: plane,
        agent_id: "agent",
        session_version: 1,
        title: "",
        status: "idle",
        turns: 0,
        cost_micros: 0,
        created_at: chrono::Utc::now(),
        last_activity_at: chrono::Utc::now(),
    };
    cp.db
        .dp_upsert_session_summary(summary("session_a", "dp-1"))
        .await
        .unwrap();
    let before = cp.db.dp_data_plane("dp-1").await.unwrap().unwrap();

    assert_eq!(
        cp.db
            .dp_rename_data_plane("dp-1", "us-east-1")
            .await
            .unwrap(),
        (1, 1)
    );
    let renamed = cp.db.dp_data_plane("us-east-1").await.unwrap().unwrap();
    assert_eq!(
        (renamed.url, renamed.admin_url),
        (before.url, before.admin_url)
    );
    assert!(cp.db.dp_data_plane("dp-1").await.unwrap().is_some(), "kept");
    assert_eq!(
        cp.db.dp_org(ORG).await.unwrap().unwrap().data_plane_id,
        "us-east-1"
    );
    let (token, _) = tokens::issue(&cp, ORG, "user-1").await.unwrap();
    let jwks: jsonwebtoken::jwk::JwkSet =
        serde_json::from_value(tokens::jwks(&cp).await.unwrap()).unwrap();
    let kid = jsonwebtoken::decode_header(&token).unwrap().kid.unwrap();
    let key = jsonwebtoken::DecodingKey::from_jwk(jwks.find(&kid).unwrap()).unwrap();
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::EdDSA);
    validation.validate_aud = false;
    let claims = jsonwebtoken::decode::<dp::OrgTokenClaims>(&token, &key, &validation)
        .unwrap()
        .claims;
    assert_eq!(claims.dp, "us-east-1", "tokens name the new id");

    // A fleet still reporting the old id wrote a summary meanwhile.
    cp.db
        .dp_upsert_session_summary(summary("session_b", "dp-1"))
        .await
        .unwrap();
    assert_eq!(
        cp.db
            .dp_rename_data_plane("dp-1", "us-east-1")
            .await
            .unwrap(),
        (0, 1)
    );
    assert!(cp.db.dp_rename_data_plane("dp-9", "x").await.is_err());
    assert!(
        cp.db
            .dp_rename_data_plane("us-east-1", "us-east-1")
            .await
            .is_err()
    );
}

/// A data plane started over empty has none of its orgs' keys or config,
/// and nothing would send them again: `rejoin` enables each org once more,
/// with the same data key, then sends it a full snapshot.
#[tokio::test]
async fn a_data_plane_started_over_gets_its_orgs_again() {
    let (cp, seen, _) = control_plane().await;
    outbox::deliver_due(&cp).await.unwrap();
    put_secret(&cp, ORG, "github", b"ghp_1").await.unwrap();
    outbox::deliver_due(&cp).await.unwrap();
    assert_eq!(outbox::deliver_due(&cp).await.unwrap(), 0);
    let before = seen.lock().enabled[0].clone();

    // The fleet is rebuilt empty.
    *seen.lock() = Seen::default();
    assert!(cp.db.dp_rejoin("dp-2").await.unwrap() == 0, "another plane");
    assert_eq!(cp.db.dp_rejoin("dp-1").await.unwrap(), 1);
    assert_eq!(outbox::deliver_due(&cp).await.unwrap(), 1);

    let seen = seen.lock();
    assert_eq!(seen.enabled.len(), 1);
    assert_eq!(seen.enabled[0].data_key_id, before.data_key_id);
    assert_eq!(seen.enabled[0].command_id, before.command_id);
    let (_, update) = seen.updates.last().unwrap();
    assert_eq!(update.base_version, 0, "a full snapshot");
    assert!(kinds(update).contains(&"Secret".to_owned()));
}

/// The gate's propagation number: an edit reaches the data plane through
/// NOTIFY, well under a second.
#[tokio::test]
async fn config_reaches_the_data_plane_in_under_a_second() {
    let (cp, seen, _) = control_plane().await;
    tokio::spawn(outbox::run_dispatcher(cp.clone()));
    let wait_for = |n: usize| {
        let seen = seen.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(10);
            while seen.lock().updates.len() < n {
                assert!(Instant::now() < deadline, "no delivery");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            seen.lock().updates[n - 1].0
        }
    };
    wait_for(1).await;
    let mut lags = Vec::new();
    for i in 0..40 {
        let n = seen.lock().updates.len();
        let started = Instant::now();
        put_secret(&cp, ORG, &format!("s{i}"), b"x").await.unwrap();
        let arrived = wait_for(n + 1).await;
        lags.push(arrived.duration_since(started));
    }
    lags.sort();
    let p99 = lags[lags.len() * 99 / 100 - 1];
    println!(
        "config propagation p50 {:?} p99 {:?}",
        lags[lags.len() / 2],
        p99
    );
    assert!(p99 < Duration::from_secs(1), "p99 {p99:?}");
}

fn record(index: u64, record: Record) -> FeedRecord {
    FeedRecord {
        index,
        ordinal: 0,
        org_id: org_public(ORG),
        at_unix_ms: chrono::Utc::now().timestamp_millis(),
        labels: Default::default(),
        record,
    }
}

fn usage(attempt: &str, cost: i64) -> Record {
    Record::Usage {
        session_id: "s1".into(),
        turn_id: "t1".into(),
        attempt_id: attempt.into(),
        unresolved: false,
        agent_id: "ak_1".into(),
        agent_hash: String::new(),
        provider: "openrouter".into(),
        model: "muse-1.3-contributor".into(),
        input_tokens: 10,
        output_tokens: 5,
        cached_tokens: 0,
        cost_micros: cost,
        kind: "model".into(),
    }
}

fn summary(version: u64, turns: u64) -> Record {
    Record::Session {
        session_id: "s1".into(),
        session_version: version,
        agent_id: "ak_1".into(),
        title: "A session".into(),
        status: "idle".into(),
        created_unix_ms: 0,
        last_activity_unix_ms: chrono::Utc::now().timestamp_millis(),
        turns,
        cost_micros: 0,
        last_turn: "completed".into(),
    }
}

#[tokio::test]
async fn the_feed_is_stored_once_through_retries_and_a_replay() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    let batch = |incarnation: u64, records: Vec<FeedRecord>| FeedBatch {
        data_plane: "dp-1".into(),
        source: "shard-0".into(),
        incarnation,
        records,
    };
    let first = batch(
        1,
        vec![
            record(1, usage("a1", 1_000)),
            record(2, summary(2, 1)),
            record(
                3,
                Record::OrgEvent {
                    kind: "suspended".into(),
                    detail: String::new(),
                },
            ),
        ],
    );
    let ack = feed::ingest(&cp, &budgets, &[], first.clone())
        .await
        .unwrap();
    assert_eq!(ack.stored_through, (3, 0));
    // The same batch again (a lost acknowledgement), then a replay under
    // another incarnation: positions and attempt ids keep it once.
    feed::ingest(&cp, &budgets, &[], first).await.unwrap();
    let replay = batch(
        2,
        vec![record(1, usage("a1", 1_000)), record(2, summary(1, 0))],
    );
    feed::ingest(&cp, &budgets, &[], replay).await.unwrap();
    let journaled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM usage_journal WHERE org_id = $1 AND source_type = 'data_plane'",
    )
    .bind(ORG)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(journaled, 1);
    let feed_cost: i64 =
        sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(feed_cost, 1_000);
    let sessions = cp.db.dp_session_summaries(ORG, 10).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].3, 1,
        "an older summary never replaces a newer one"
    );
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM dp_org_events WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(events, 1);
}

async fn org_policy(cp: &ControlPlane, limit_usd: f64) {
    cp.db
        .create_budget(crate::storage::CreateBudgetRow {
            org_id: ORG,
            subject_type: "org".into(),
            subject_id: org_public(ORG),
            currency: "usd".into(),
            limit: limit_usd,
            soft_limit: None,
            period: None,
            metadata: None,
        })
        .await
        .unwrap();
}

fn ask(id: &str, want: i64, settlements: Vec<GrantSettlement>) -> AllowanceRequest {
    AllowanceRequest {
        request_id: id.into(),
        shard: "shard-0".into(),
        incarnation: 1,
        want_micros: want,
        settlements,
    }
}

#[tokio::test]
async fn a_retried_request_gets_the_same_grant_and_a_suspended_org_none() {
    let (cp, _, _) = control_plane().await;
    let first = allowances::answer(&cp, ORG, &ask("r1", 500_000, vec![]))
        .await
        .unwrap();
    assert_eq!(first.granted_micros, 500_000, "no policy: no cap");
    let again = allowances::answer(&cp, ORG, &ask("r1", 500_000, vec![]))
        .await
        .unwrap();
    assert_eq!(again, first);
    cp.db.dp_set_org_state(ORG, "suspended").await.unwrap();
    let refused = allowances::answer(&cp, ORG, &ask("r2", 500_000, vec![]))
        .await
        .unwrap();
    assert_eq!(refused.granted_micros, 0);
    assert_eq!(refused.reason.as_deref(), Some("suspended"));
}

/// The gate's money check: shards asking at once, retrying, settling late
/// and in any order never get more than the org's policy allows.
#[tokio::test]
async fn allowances_never_overspend_under_concurrency_and_retries() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await; // $1 = 1_000_000 micros
    let cap = 1_000_000;
    let budgets = BudgetService::new(cp.db.clone());
    let mut tasks = tokio::task::JoinSet::new();
    for shard in 0..8 {
        let cp = cp.clone();
        tasks.spawn(async move {
            let mut grants: Vec<(String, i64, i64)> = Vec::new(); // (id, granted, used)
            for n in 0..12 {
                // Settle what was spent so far; close every other grant.
                let settlements = grants
                    .iter()
                    .enumerate()
                    .map(|(i, (id, _, used))| GrantSettlement {
                        grant_id: id.clone(),
                        used_micros: *used,
                        reserved_micros: 0,
                        closed: i % 2 == 0,
                    })
                    .collect();
                let request = ask(&format!("c{shard}-{n}"), 150_000, settlements);
                let grant = allowances::answer(&cp, ORG, &request).await.unwrap();
                // A lost reply: the retry must be the same grant.
                let retry = allowances::answer(&cp, ORG, &request).await.unwrap();
                assert_eq!(retry, grant);
                if grant.granted_micros > 0 {
                    // Spend most of it.
                    grants.push((
                        grant.grant_id,
                        grant.granted_micros,
                        grant.granted_micros * 3 / 4,
                    ));
                }
            }
            grants
        });
    }
    let mut all = Vec::new();
    while let Some(grants) = tasks.join_next().await {
        all.extend(grants.unwrap());
    }
    // Whatever the shards could spend: every grant whole (open grants could
    // still be spent), never above the cap.
    let ledger = cp.db.dp_grants(ORG).await.unwrap();
    let exposure: i64 = ledger
        .iter()
        .map(|g| {
            if g.closed {
                g.used_micros
            } else {
                g.granted_micros
            }
        })
        .sum();
    assert!(exposure <= cap, "exposure {exposure} over the cap {cap}");
    // The feed then charges what was spent: the policy is debited, and the
    // ledger still never lets more out.
    for (i, (_, _, used)) in all.iter().enumerate() {
        let batch = FeedBatch {
            data_plane: "dp-1".into(),
            source: "shard-x".into(),
            incarnation: 1,
            records: vec![record(i as u64 + 1, usage(&format!("u{i}"), *used))],
        };
        feed::ingest(&cp, &budgets, &[], batch).await.unwrap();
    }
    let more = allowances::answer(&cp, ORG, &ask("after", cap, vec![]))
        .await
        .unwrap();
    let spent: i64 = all.iter().map(|(_, _, used)| used).sum();
    let open: i64 = cp
        .db
        .dp_grants(ORG)
        .await
        .unwrap()
        .iter()
        .filter(|g| !g.closed && g.grant_id != more.grant_id)
        .map(|g| g.granted_micros - g.used_micros)
        .sum();
    assert!(
        spent + open + more.granted_micros <= cap,
        "spent {spent} + open {open} + new {} over {cap}",
        more.granted_micros
    );
}

#[tokio::test]
async fn an_org_token_verifies_with_the_published_keys() {
    let (cp, _, _) = control_plane().await;
    let (token, exp) = tokens::issue(&cp, ORG, "user-1").await.unwrap();
    assert!(exp > chrono::Utc::now().timestamp());
    let jwks: jsonwebtoken::jwk::JwkSet =
        serde_json::from_value(tokens::jwks(&cp).await.unwrap()).unwrap();
    let kid = jsonwebtoken::decode_header(&token).unwrap().kid.unwrap();
    let key = jsonwebtoken::DecodingKey::from_jwk(jwks.find(&kid).unwrap()).unwrap();
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::EdDSA);
    validation.validate_aud = false;
    let claims = jsonwebtoken::decode::<dp::OrgTokenClaims>(&token, &key, &validation)
        .unwrap()
        .claims;
    assert_eq!(claims.org, org_public(ORG));
    assert_eq!(claims.dp, "dp-1");
    assert_eq!(claims.scope, tokens::SESSIONS_SCOPE);
    // One key, however many tokens.
    tokens::issue(&cp, ORG, "user-2").await.unwrap();
    assert_eq!(cp.db.dp_signing_keys().await.unwrap().len(), 1);
    // An org that is not on a data plane gets none.
    assert!(tokens::issue(&cp, 3, "user-1").await.is_err());
}

#[test]
fn org_ids_round_trip_and_strangers_do_not_parse() {
    assert_eq!(org_internal(&org_public(ORG)), Some(ORG));
    assert_eq!(org_internal("org_nonsense"), None);
    assert_eq!(org_internal(""), None);
}

/// A harness of `org`, for sessions.
/// A model of `org`'s own, named `name`, on an OpenRouter provider.
async fn model(db: &StorageBackend, org: i64, name: &str) -> everruns_contracts::typed_id::ModelId {
    let provider = db
        .create_provider(
            org,
            crate::storage::CreateProviderRow {
                name: format!("Provider {}", uuid::Uuid::new_v4().simple()),
                provider_type: "openrouter".into(),
                base_url: None,
                api_key_encrypted: None,
                settings: None,
            },
        )
        .await
        .unwrap();
    db.create_model(
        org,
        crate::storage::CreateModelRow {
            provider_id: provider.id,
            model_id: name.into(),
            display_name: name.into(),
            capabilities: vec![],
            is_favorite: false,
            enabled: true,
            source: "manual".into(),
            provider_metadata: None,
        },
    )
    .await
    .unwrap()
    .id
}

async fn harness(db: &StorageBackend, org: i64) -> everruns_contracts::typed_id::HarnessId {
    db.create_harness(
        org,
        crate::storage::CreateHarnessRow {
            localizations: Default::default(),
            name: format!("Test harness {}", uuid::Uuid::new_v4().simple()),
            display_name: None,
            icon: None,
            description: None,
            intro_markdown: None,
            short_description: None,
            starters: json!([]),
            system_prompt: Some("You are helpful.".to_string()),
            parent_harness_id: None,
            default_model_id: None,
            tags: vec![],
            initial_files: json!([]),
            mcp_servers: json!({}),
            is_built_in: false,
            network_access: None,
            embedder_metadata: json!({}),
        },
    )
    .await
    .expect("create harness")
    .id
}

/// A v2 org's session: the data plane gets the agent first, then creates the
/// session under the record's own id; the session is marked as the data
/// plane's, so its messages never reach the platform's workers.
#[tokio::test]
async fn a_v2_session_runs_on_the_data_plane_under_its_records_id() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    // A session's own starter files ride along with the create.
    row.initial_files = json!([{ "path": "/brief.md", "content": "Read me." }]);
    let id = cp.db.create_session(row).await.unwrap().id;
    assert!(!sessions::runs_on_data_plane(&cp, ORG, id).await.unwrap());

    let brief = everruns_core::session_file::InitialFile {
        path: "/brief.md".into(),
        content: "Read me.".into(),
        encoding: "text".into(),
        is_readonly: false,
    };
    sessions::created(&cp, ORG, id, harness, None, &[brief], None)
        .await
        .unwrap();
    let (key, _) = crate::domains::agent_definitions::key_for(&cp.db, ORG, harness, None)
        .await
        .unwrap();
    {
        let seen = seen.lock();
        let (org, body, applied) = seen.sessions.last().expect("created on the data plane");
        assert_eq!(org, &org_public(ORG));
        assert_eq!(body["id"], json!(id.to_string()));
        assert_eq!(body["agent_ref"], json!(key));
        assert_eq!(body["initial_files"][0]["path"], "/brief.md");
        // No settings of its own: it runs its agent's shared declaration.
        assert!(body.get("definition").is_none());
        // The agent was delivered before the create.
        let agents: Vec<&ConfigUpdate> = seen
            .updates
            .iter()
            .map(|(_, u)| u)
            .filter(|u| u.version <= *applied && kinds(u).iter().any(|k| k == "Agent"))
            .collect();
        assert!(!agents.is_empty(), "the agent reached the data plane first");
    }
    assert!(sessions::runs_on_data_plane(&cp, ORG, id).await.unwrap());

    // A turn's summary from the feed shows on the record.
    let at = chrono::Utc::now();
    cp.db
        .dp_apply_session_summary(ORG, id.uuid(), "completed", at)
        .await
        .unwrap();
    let record = cp.db.get_session(ORG, id).await.unwrap().unwrap();
    assert_eq!(record.status, "idle");
    assert_eq!(record.last_turn_status.as_deref(), Some("completed"));

    // A v1 org's session is left to the platform's workers.
    let v1 = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(3))
        .await;
    if let Ok(v1) = v1 {
        let before = seen.lock().sessions.len();
        sessions::created(&cp, 3, v1.id, harness, None, &[], None)
            .await
            .unwrap();
        assert_eq!(seen.lock().sessions.len(), before);
        assert!(!sessions::runs_on_data_plane(&cp, 3, v1.id).await.unwrap());
    }
}

/// A v2 session created with its own settings runs its own declaration of
/// its agent, sent with the create: the session's prompt after the agent's,
/// its client tools and iteration cap (data plane v2 parity gap 4).
#[tokio::test]
async fn a_v2_session_with_its_own_settings_runs_its_own_declaration() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    let request: crate::domains::sessions::types::CreateSessionRequest =
        serde_json::from_value(json!({
            "system_prompt": "Grade the answer.",
            "hints": { "communication": "explicit" },
            "tools": [{
                "type": "client_side",
                "name": "submit_grade",
                "description": "Record the grade.",
                "parameters": { "type": "object" }
            }],
            "max_iterations": 4
        }))
        .unwrap();
    let layer = sessions::session_layer(&request).expect("the session has its own settings");
    sessions::created(&cp, ORG, id, harness, None, &[], Some(layer))
        .await
        .unwrap();
    let (key, _) = crate::domains::agent_definitions::key_for(&cp.db, ORG, harness, None)
        .await
        .unwrap();
    let seen = seen.lock();
    let (_, body, _) = seen.sessions.last().expect("created on the data plane");
    assert_eq!(body["agent_ref"], json!(key));
    let definition = everruns::hosting::RuntimeAgent::new(body["definition"].clone());
    let package = definition.package().expect("a valid declaration");
    let manifest = package.manifest();
    assert!(
        manifest.instructions.ends_with("\n\nGrade the answer."),
        "{}",
        manifest.instructions
    );
    assert_eq!(manifest.tools.len(), 1);
    assert_eq!(manifest.max_iterations, Some(4));
    assert_eq!(
        manifest.communication,
        Some(everruns_contracts::runtime::conversation::Communication::Explicit)
    );
    let only_hint = serde_json::from_value(json!({"hints":{"communication":"explicit"}})).unwrap();
    assert!(sessions::session_layer(&only_hint).is_some());
    // No setting of its own: no declaration of its own.
    let plain: crate::domains::sessions::types::CreateSessionRequest =
        serde_json::from_value(json!({ "system_prompt": "  " })).unwrap();
    assert!(sessions::session_layer(&plain).is_none());
}

/// A v2 session that chose its own model runs that model, by name, not its
/// agent's or the org's (v2 parity S1: open sessions set `model_id` and ran
/// the default instead); the stored id never reaches the declaration.
#[tokio::test]
async fn a_v2_session_with_its_own_model_runs_that_model() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let chosen = model(&cp.db, ORG, "muse-1.3-session-choice").await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    row.model_id = Some(chosen);
    let id = cp.db.create_session(row).await.unwrap().id;
    let request: crate::domains::sessions::types::CreateSessionRequest =
        serde_json::from_value(json!({ "model_id": chosen.to_string() })).unwrap();
    let layer = sessions::session_layer(&request).expect("a model of its own is a setting");
    sessions::created(&cp, ORG, id, harness, None, &[], Some(layer))
        .await
        .unwrap();
    let seen = seen.lock();
    let (_, body, _) = seen.sessions.last().expect("created on the data plane");
    let definition = everruns::hosting::RuntimeAgent::new(body["definition"].clone());
    let package = definition.package().expect("a valid declaration");
    let model = package.manifest().model.as_ref().expect("a model");
    assert_eq!(model.spec.model, "muse-1.3-session-choice");
    let text = body["definition"].to_string();
    assert!(!text.contains(&chosen.to_string()), "{text}");
    assert!(!text.contains(&chosen.uuid().to_string()), "{text}");
}

/// A model changed on a running v2 session goes to its shard as the binding
/// the control plane resolves; clearing it sends the agent's own model
/// again, and a v1 session is left to its record.
#[tokio::test]
async fn a_model_changed_on_a_v2_session_reaches_its_shard() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let chosen = model(&cp.db, ORG, "muse-1.3-changed-later").await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    // Not on the data plane yet: nothing to send.
    sessions::model_changed(&cp, ORG, id, harness, None, Some(chosen))
        .await
        .unwrap();
    assert!(seen.lock().commands.is_empty());

    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    sessions::model_changed(&cp, ORG, id, harness, None, Some(chosen))
        .await
        .unwrap();
    let sent = |seen: &Seen| -> Vec<Value> {
        seen.commands
            .iter()
            .filter(|(s, c, _)| s == &id.to_string() && c == "model")
            .map(|(_, _, body)| body.clone())
            .collect()
    };
    let bodies = sent(&seen.lock());
    assert_eq!(bodies.len(), 1);
    let binding: everruns_contracts::ModelBinding =
        serde_json::from_value(bodies[0]["model"].clone()).expect("a model binding");
    assert_eq!(binding.spec.model, "muse-1.3-changed-later");
    assert!(
        !bodies[0].to_string().contains(&chosen.uuid().to_string()),
        "the shard gets the model, not the control plane's id"
    );

    sessions::model_changed(&cp, ORG, id, harness, None, None)
        .await
        .unwrap();
    // The harness's own model, when it has one; none leaves the shard's.
    if let Some(cleared) = sent(&seen.lock()).get(1) {
        let binding: everruns_contracts::ModelBinding =
            serde_json::from_value(cleared["model"].clone()).expect("a model binding");
        assert_ne!(binding.spec.model, "muse-1.3-changed-later");
    }
}

/// An edited agent reaches the v2 sessions running it: each is sent what a
/// create of it would send now, its agent by key and, for one with settings
/// of its own, its own declaration read back from its record.
#[tokio::test]
async fn an_edited_agent_reaches_the_v2_sessions_running_it() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut ids = Vec::new();
    for prompt in [None, Some("Answer in French.")] {
        let mut row = crate::storage::test_database::test_session_row(ORG);
        row.harness_id = Some(harness);
        row.system_prompt = prompt.map(str::to_owned);
        let id = cp.db.create_session(row).await.unwrap().id;
        let layer =
            prompt.map(
                |prompt| everruns_contracts::runtime::config_layer::AgentConfigOverlay {
                    system_prompt: Some(prompt.to_owned()),
                    ..Default::default()
                },
            );
        sessions::created(&cp, ORG, id, harness, None, &[], layer)
            .await
            .unwrap();
        ids.push(id);
    }
    // A v1 session of the org is not the data plane's.
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let v1 = cp.db.create_session(row).await.unwrap().id;
    assert!(!sessions::redefine(&cp, ORG, v1).await.unwrap());

    let (key, _) = crate::domains::agent_definitions::key_for(&cp.db, ORG, harness, None)
        .await
        .unwrap();
    let changed = sessions::redefine_agent_sessions(cp.clone(), ORG, key.clone())
        .await
        .unwrap();
    assert_eq!(changed, 2);
    let seen = seen.lock();
    let sent = |id: &everruns_contracts::typed_id::SessionId| -> Value {
        seen.commands
            .iter()
            .find(|(s, c, _)| s == &id.to_string() && c == "definition")
            .map(|(_, _, body)| body.clone())
            .expect("sent its definition")
    };
    let plain = sent(&ids[0]);
    assert_eq!(plain["agent_ref"], key.as_str(), "{plain}");
    assert!(plain.get("definition").is_none(), "runs its agent: {plain}");
    let own = sent(&ids[1]);
    assert_eq!(own["agent_ref"], key.as_str(), "{own}");
    assert!(
        own["definition"].to_string().contains("Answer in French."),
        "its own prompt on top: {own}"
    );
}

/// An agent trigger's run on a v2 session goes to the data plane under the
/// trigger's origin, with an id a retried dispatch repeats; a v1 session is
/// left to the ordinary path, and a saved script's run carries its script.
#[tokio::test]
async fn a_trigger_run_on_a_v2_session_goes_to_the_data_plane() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    let origin = everruns_core::message::MessageOrigin::new(
        everruns_core::message::MessageOriginKind::AgentTrigger,
    )
    .with_source_id("trigger_1".to_string())
    .with_name("Schedule");
    let script: everruns_contracts::runtime::saved_scripts::ScriptRun =
        serde_json::from_value(json!({ "script": "triage" })).unwrap();
    let run = |script| sessions::TriggerRun {
        org_id: ORG,
        session: id,
        key: Some("trigger_1:request_1".into()),
        text: "check the queue",
        origin: &origin,
        script,
    };
    // Not on the data plane yet: the ordinary path takes it.
    assert!(!run(None).admit(&cp).await.unwrap());
    assert!(seen.lock().messages.is_empty());

    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    assert!(run(None).admit(&cp).await.unwrap());
    assert!(run(None).admit(&cp).await.unwrap());
    {
        let seen = seen.lock();
        assert_eq!(seen.messages.len(), 2);
        let (org, session, body) = &seen.messages[0];
        assert_eq!(org, &org_public(ORG));
        assert_eq!(session, &id.to_string());
        assert_eq!(body["text"], "check the queue");
        assert_eq!(body["origin"]["kind"], "agent_trigger", "{body}");
        assert_eq!(
            body["id"], seen.messages[1].2["id"],
            "a retry repeats the id"
        );
    }
    assert!(run(Some(&script)).admit(&cp).await.unwrap());
    let seen = seen.lock();
    let body = &seen.messages[2].2;
    assert_eq!(
        body["metadata"][everruns_contracts::runtime::saved_scripts::SCRIPT_RUN_METADATA_KEY]["script"],
        "triage",
        "{body}"
    );
}

/// An org's model provider reaches the data plane as a connection and a
/// sealed key, sealed again only when the key changes, and leaves when the
/// provider does.
#[tokio::test]
async fn a_providers_key_travels_sealed_and_only_when_it_changed() {
    let (cp, _seen, _) = control_plane().await;
    let encryption = test_encryption();
    let provider = cp
        .db
        .create_provider(
            ORG,
            crate::storage::CreateProviderRow {
                name: "Acme Router".into(),
                provider_type: "openrouter".into(),
                base_url: Some("https://acme.example/v1".into()),
                api_key_encrypted: Some(encryption.encrypt_string("sk-acme-1").unwrap()),
                settings: None,
            },
        )
        .await
        .unwrap();
    providers::sync(&cp, ORG).await.unwrap();
    let id = dp::llm_provider_connection(
        everruns_contracts::runtime_provider::ProviderKey::new("Acme Router").as_str(),
    );
    let connection = cp
        .db
        .dp_item(ORG, "connection", &id)
        .await
        .unwrap()
        .unwrap();
    let Some(ConfigChange::Connection(c)) = ConfigChange::parse(&connection.body.unwrap()) else {
        panic!("a connection");
    };
    let settings: dp::LlmProviderSettings = serde_json::from_value(c.settings).unwrap();
    assert_eq!(settings.provider_type, "openrouter");
    assert_eq!(
        settings.base_url.as_deref(),
        Some("https://acme.example/v1")
    );
    assert_eq!(c.token_secret_id, id);
    let org = cp.db.dp_org(ORG).await.unwrap().unwrap();
    let opened = |cp: &ControlPlane| {
        let cp = cp.clone();
        let id = id.clone();
        let org = org.clone();
        async move {
            let item = cp.db.dp_item(ORG, "secret", &id).await.unwrap().unwrap();
            let Some(ConfigChange::Secret(sealed)) = ConfigChange::parse(&item.body.unwrap())
            else {
                panic!("a secret");
            };
            (
                item.version,
                seal::unseal(&cp.data_key(&org).unwrap(), &org_public(ORG), &sealed).unwrap(),
            )
        }
    };
    let (version, key) = opened(&cp).await;
    assert_eq!(key, b"sk-acme-1");

    // Unchanged: nothing written.
    let before = cp.db.dp_org(ORG).await.unwrap().unwrap().version;
    providers::sync(&cp, ORG).await.unwrap();
    assert_eq!(cp.db.dp_org(ORG).await.unwrap().unwrap().version, before);

    // A new key is sealed again.
    cp.db
        .update_provider(
            ORG,
            provider.id.uuid(),
            crate::storage::UpdateProvider {
                api_key_encrypted: Some(encryption.encrypt_string("sk-acme-2").unwrap()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    providers::sync(&cp, ORG).await.unwrap();
    let (newer, key) = opened(&cp).await;
    assert!(newer > version);
    assert_eq!(key, b"sk-acme-2");

    // Gone from the org: gone from the data plane.
    cp.db
        .delete_provider(ORG, provider.id.uuid())
        .await
        .unwrap();
    providers::sync(&cp, ORG).await.unwrap();
    let live = cp.db.dp_items_live(ORG).await.unwrap();
    assert!(live.iter().all(|item| item.item_id != id), "{live:?}");
}

/// The org's console Chat, as `platform_chat_agent::initialize` makes it:
/// its public id carries its own id, and it has the platform and the
/// person's own MCP servers.
async fn console_chat(cp: &ControlPlane) -> crate::storage::AgentRow {
    let harness = harness(&cp.db, ORG).await;
    let id = everruns_contracts::typed_id::AgentId::new();
    let chat = cp
        .db
        .create_agent_with_id(ORG, id, crate::platform_chat_agent::definition(harness, id))
        .await
        .unwrap()
        .expect("a new id");
    cp.db
        .set_agent_capabilities(
            id.uuid(),
            vec![
                ("platform".into(), 0, json!({ "surface": "native" })),
                ("user_mcp".into(), 1, json!({ "manage": true })),
            ],
        )
        .await
        .unwrap();
    chat
}

/// The console's own Chat runs on the data plane in a v2 org (parity,
/// Phase B): its declaration carries the page tools as tools the browser
/// runs, with the platform tools, and it is in the org's catalog like any
/// agent, for its coordination to hand work to.
#[tokio::test]
async fn the_consoles_chat_runs_on_the_data_plane_with_its_page_tools() {
    use everruns_contracts::tool_types::ToolDefinition;
    let (cp, _, _) = control_plane().await;
    let chat = console_chat(&cp).await;
    let layers =
        crate::domains::agent_definitions::resolve(&cp.db, ORG, chat.harness_id, Some(chat.id))
            .await
            .unwrap();
    let package = crate::domains::agent_definitions::compile(&layers)
        .unwrap()
        .package()
        .unwrap();
    let manifest = package.manifest();
    let client: Vec<&str> = manifest
        .tools
        .iter()
        .filter(|tool| matches!(tool, ToolDefinition::ClientSide(_)))
        .map(|tool| tool.name())
        .collect();
    assert!(client.contains(&"read_page_draft"), "{client:?}");
    assert!(client.contains(&"patch_page_draft"), "{client:?}");
    assert!(
        manifest.capabilities.iter().any(|c| c.id() == "platform"),
        "{:?}",
        manifest.capabilities
    );

    let (key, _) =
        crate::domains::agent_definitions::key_for(&cp.db, ORG, chat.harness_id, Some(chat.id))
            .await
            .unwrap();
    let card = catalog::card(&cp, ORG, &key).await.unwrap();
    assert_eq!(
        card.map(|card| card.agent_id),
        Some(chat.id.to_string()),
        "the Chat is in the catalog"
    );
}

/// Every agent of a v2 org is in its data plane's catalog: its own key
/// carries a card with the platform's ids, so a tool that names the agent
/// finds it. A deleted agent leaves the catalog.
#[tokio::test]
async fn an_orgs_agents_are_in_its_data_planes_catalog() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    // A real agent's public id carries its own id.
    let id = everruns_contracts::typed_id::AgentId::new();
    let mut helper = crate::platform_chat_agent::definition(harness, id);
    helper.name = format!("helper-{}", uuid::Uuid::new_v4().simple());
    helper.is_built_in = false;
    let helper = cp
        .db
        .create_agent_with_id(ORG, id, helper)
        .await
        .unwrap()
        .expect("a new id");

    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let (key, _) =
        crate::domains::agent_definitions::key_for(&cp.db, ORG, harness, Some(helper.id))
            .await
            .unwrap();
    let item = cp.db.dp_item(ORG, "agent", &key).await.unwrap().unwrap();
    let body = item.body.unwrap();
    assert_eq!(body["card"]["agent_id"], helper.id.to_string());
    assert_eq!(body["card"]["harness_id"], harness.to_string());
    assert_eq!(body["card"]["agent"]["name"], helper.name.as_str());

    // Already carded: a second edit writes nothing.
    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let again = cp.db.dp_item(ORG, "agent", &key).await.unwrap().unwrap();
    assert_eq!(again.version, item.version);

    // Deleted as the console does: archived, then deleted.
    assert!(cp.db.delete_agent(ORG, helper.id).await.unwrap());
    assert!(cp.db.destroy_agent(ORG, helper.id).await.unwrap());
    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let live = cp.db.dp_items_live(ORG).await.unwrap();
    assert!(live.iter().all(|item| item.item_id != key), "{live:?}");
}

mod calls;
mod event_tap;
mod feed_parking;
mod mcp;
mod memory;
mod moves;
mod org_settings;
mod routing;
mod sandboxes;
mod session_reads;
mod shapes;
mod spend_holds;
mod sqldb;
mod subagents;
mod task_webhooks;
mod user_mcp;

#[tokio::test]
async fn investigation_reads_use_the_shards_cost_and_schedule_authority() {
    use crate::domains::common::{Command, Ctx};
    use crate::domains::session_cost::GetSessionCost;
    use crate::domains::session_schedules::{SessionScheduleService, reads::ListSessionSchedules};
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    let now = chrono::Utc::now();
    let schedule = SessionScheduleService::new(cp.db.clone())
        .create(
            ORG,
            id,
            "legacy record".into(),
            None,
            Some(now + chrono::Duration::hours(1)),
            "UTC".into(),
        )
        .await
        .unwrap();
    let mut shard_schedule = serde_json::to_value(&schedule).unwrap();
    shard_schedule["description"] = json!("shard-owned follow-up");
    seen.lock()
        .reads
        .insert("schedules".into(), json!([shard_schedule]));
    seen.lock().reads.insert(
        "cost".into(),
        json!({"generations":[{
        "turn_id":null,"created_at":now,"provider":"openrouter","model":"unknown-model",
        "input_tokens":100,"output_tokens":10,"cache_read_tokens":0,"cache_creation_tokens":0,
        "actual_cost_usd":2.5,"estimated_cost_usd":null
    }],"origins":[]}),
    );
    seen.lock()
        .reads
        .insert("trace".into(), json!(dp::SessionTraceRows::default()));
    let ctx = Ctx::minimal_for_test(everruns_core::Caller::internal(ORG), cp.db.clone(), None);
    let listed = ListSessionSchedules { session_id: id }
        .run(&ctx)
        .await
        .unwrap();
    assert_eq!(listed[0].description, "shard-owned follow-up");
    let cost = GetSessionCost {
        session_id: id.to_string(),
        from: Some(now),
        to: Some(now + chrono::Duration::seconds(1)),
    }
    .run(&ctx)
    .await
    .unwrap();
    assert_eq!(cost.total_usd, 2.5);
    let excluded = GetSessionCost {
        session_id: id.to_string(),
        from: Some(now + chrono::Duration::seconds(1)),
        to: None,
    }
    .run(&ctx)
    .await
    .unwrap();
    assert_eq!(excluded.total_usd, 0.0);
    seen.lock().reads.insert("cost".into(), json!(true));
    assert!(
        GetSessionCost {
            session_id: id.to_string(),
            from: None,
            to: None
        }
        .run(&ctx)
        .await
        .is_err(),
        "unavailable shard evidence must not fall back to a legacy total"
    );
}
