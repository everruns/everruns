//! Moving a running v1 session onto its org's data plane (`moves.rs`), on a
//! real database against the stub data plane: switched first, then its
//! conversation, storage, files and SQL databases imported, its v1 log
//! kept, and the session opened to messages last.

use base64::Engine as _;
use everruns_core::message::{ContentPart, RuntimeMessage};

use super::*;
use crate::domains::data_plane::moves::{self, Moved};
use crate::storage::{
    CreateEventRow, CreateSessionFileRow, UpsertSessionKeyValue, UpsertSessionSecret,
};
use everruns_contracts::typed_id::SessionId;

/// A v1 session of `ORG` that talked: a question, an answer that called a
/// tool, a second question; a value, a secret, a bound secret, two files.
async fn v1_session(cp: &ControlPlane) -> crate::storage::SessionRow {
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    row.system_prompt = Some("Answer briefly.".into());
    // Its own model, capability and room sends move with it (v2 parity S1).
    row.model_id = Some(model(&cp.db, ORG, "muse-1.3-moved-choice").await);
    row.capabilities = json!([{ "ref": "current_time" }]);
    row.hints = Some(json!({ "communication": "explicit" }));
    let session = cp.db.create_session(row).await.unwrap();
    let mut answer = RuntimeMessage::assistant("first answer");
    answer.content.push(ContentPart::tool_call(
        "call_1",
        "search",
        serde_json::json!({}),
    ));
    for (event_type, data) in [
        ("turn.started", json!({})),
        (
            "input.message",
            json!({ "message": RuntimeMessage::user("first question") }),
        ),
        ("output.message.completed", json!({ "message": answer })),
        ("turn.completed", json!({})),
        (
            "input.message",
            json!({ "message": RuntimeMessage::user("second question") }),
        ),
    ] {
        cp.db
            .create_event(CreateEventRow {
                session_id: session.id,
                event_type: event_type.into(),
                ts: chrono::Utc::now(),
                context: json!({}),
                data,
                metadata: None,
                tags: None,
            })
            .await
            .unwrap();
    }
    cp.db
        .upsert_session_key_value(UpsertSessionKeyValue {
            session_id: session.id,
            key: "plan".into(),
            value: "step 2".into(),
        })
        .await
        .unwrap();
    let encryption = cp.encryption().unwrap();
    for (name, binding) in [
        ("API_TOKEN", None),
        (
            "BOUND_TOKEN",
            Some(
                serde_json::from_value(json!({
                    "url": "https://api.example.com",
                    "auth": { "type": "bearer" },
                }))
                .unwrap(),
            ),
        ),
    ] {
        cp.db
            .upsert_session_secret(UpsertSessionSecret {
                session_id: session.id,
                name: name.into(),
                value_encrypted: encryption.encrypt_string("s3cret").unwrap(),
                binding,
            })
            .await
            .unwrap();
    }
    let workspace = everruns_contracts::typed_id::SessionId::from_uuid(session.workspace_id);
    for (path, content) in [
        ("/notes.md", b"# Notes".to_vec()),
        ("/data.bin", vec![0xff, 0x00, 0xfe]),
    ] {
        cp.db
            .create_session_file(CreateSessionFileRow {
                session_id: workspace,
                path: path.into(),
                content: Some(content),
                is_directory: false,
                is_readonly: false,
            })
            .await
            .unwrap();
    }
    let sqldb = crate::session_sqldb::PostgresSqlDbStore::new(cp.db.database().clone());
    use everruns_contracts::session_sqldb::SessionSqlDbStore as _;
    sqldb
        .sql_execute(
            session.id,
            "notes",
            "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('kept');",
        )
        .await
        .unwrap();
    session
}

fn commands(seen: &Stub, session: &str, command: &str) -> Vec<Value> {
    seen.lock()
        .commands
        .iter()
        .filter(|(s, c, _)| s == session && c == command)
        .map(|(_, _, body)| body.clone())
        .collect()
}

#[tokio::test]
async fn a_move_batches_values_and_session_bound_secrets() {
    let (cp, seen, _) = control_plane().await;
    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    let session = v1_session(&cp).await;
    let Moved::Done(report) = moves::move_session(&cp, ORG, session.id, Duration::from_secs(5))
        .await
        .unwrap()
    else {
        panic!("moved");
    };
    assert_eq!((report.values, report.secrets), (1, 1));
    let public = session.id.to_string();
    assert!(commands(&seen, &public, "storage").is_empty());
    let batches = commands(&seen, &public, "storage-batch");
    assert_eq!(batches.len(), 1);
    let ops = batches[0]["operations"].as_array().unwrap();
    assert_eq!(ops.len(), 2);
    assert!(
        ops.iter()
            .any(|op| op["key"] == "plan" && op["value"] == "step 2")
    );
    let secret = ops.iter().find(|op| op["kind"] == "set_secret").unwrap();
    let org = cp.db.dp_org(ORG).await.unwrap().unwrap();
    let plain = seal::open_session_secret(
        &cp.data_key(&org).unwrap(),
        &org.data_key_id,
        &org_public(ORG),
        &public,
        "API_TOKEN",
        secret["sealed"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(plain, "s3cret");
    assert!(!report.left_behind.is_empty(), "bound secrets stay behind");
}

#[tokio::test]
async fn a_running_v1_session_moves_onto_its_data_plane_with_its_conversation_storage_and_files() {
    let (cp, seen, _) = control_plane().await;
    let session = v1_session(&cp).await;
    let id = session.id;
    let public = id.to_string();
    assert!(!sessions::runs_on_data_plane(&cp, ORG, id).await.unwrap());

    let Moved::Done(report) = moves::move_session(&cp, ORG, id, Duration::from_secs(5))
        .await
        .unwrap()
    else {
        panic!("moved");
    };

    // Created under its own id, with its own settings as a layer.
    {
        let seen = seen.lock();
        let (_, body, _) = seen.sessions.last().expect("created on the data plane");
        assert_eq!(body["id"], json!(public));
        assert!(
            body["definition"].to_string().contains("Answer briefly."),
            "{}",
            body["definition"]
        );
        let definition = everruns::hosting::RuntimeAgent::new(body["definition"].clone());
        let package = definition.package().expect("a valid declaration");
        let manifest = package.manifest();
        assert_eq!(
            manifest.model.as_ref().expect("a model").spec.model,
            "muse-1.3-moved-choice"
        );
        assert!(
            manifest
                .capabilities
                .iter()
                .any(|c| c.id() == "current_time"),
            "{:?}",
            manifest.capabilities
        );
        assert_eq!(
            manifest.communication,
            Some(everruns_contracts::runtime::conversation::Communication::Explicit)
        );
    }
    // The conversation, without the tool call; the v1 log stays.
    let seeded = commands(&seen, &public, "seed");
    assert_eq!(seeded.len(), 1);
    let messages = seeded[0]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert!(!seeded[0].to_string().contains("call_1"));
    assert_eq!(report.messages, 3);
    assert_eq!(
        cp.db
            .list_events(id, None, None, &[], &[], None, None)
            .await
            .unwrap()
            .len(),
        5,
        "the v1 log is kept"
    );
    // Storage: the value, the secret sealed for the session; the bound
    // secret stays behind.
    let storage = commands(&seen, &public, "storage");
    assert!(
        storage
            .iter()
            .any(|b| b["kind"] == "set_value" && b["value"] == "step 2")
    );
    let sealed = storage
        .iter()
        .find(|b| b["kind"] == "set_secret")
        .expect("the secret is copied");
    assert_eq!(sealed["name"], "API_TOKEN");
    let org = cp.db.dp_org(ORG).await.unwrap().unwrap();
    let opened = everruns_contracts::dataplane_seal::open_session_secret(
        &cp.data_key(&org).unwrap(),
        &org.data_key_id,
        &org_public(ORG),
        &public,
        "API_TOKEN",
        sealed["sealed"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(opened, "s3cret");
    assert!(!storage.iter().any(|b| b["name"] == "BOUND_TOKEN"));
    assert_eq!((report.values, report.secrets), (1, 1));
    assert!(
        report.left_behind.iter().any(|l| l.contains("BOUND_TOKEN")),
        "{report:?}"
    );
    // Files, a binary one base64 encoded.
    let files = commands(&seen, &public, "fs");
    let written: Vec<&Value> = files
        .iter()
        .flat_map(|b| b["files"].as_array().unwrap())
        .collect();
    assert_eq!(written.len(), 2);
    assert!(
        written
            .iter()
            .any(|f| f["path"] == "/data.bin" && f["encoding"] == "base64")
    );
    assert_eq!(report.files, 2);
    // The SQL database, whole: its pages in order are its SQLite file.
    let databases = commands(&seen, &public, "sqldb");
    assert_eq!(databases.len(), 1);
    assert_eq!(databases[0]["op"], "import");
    assert_eq!(databases[0]["name"], "notes");
    let file = base64::engine::general_purpose::STANDARD
        .decode(databases[0]["file"].as_str().unwrap())
        .unwrap();
    assert!(file.starts_with(b"SQLite format 3\0"));
    assert_eq!(report.databases, 1);
    // Created closed to messages, and opened only once everything is in.
    {
        let seen = seen.lock();
        let (_, body, _) = seen.sessions.last().unwrap();
        assert_eq!(body["importing"], json!(true));
        let order: Vec<&str> = seen
            .commands
            .iter()
            .filter(|(s, _, _)| s == &public)
            .map(|(_, c, _)| c.as_str())
            .collect();
        assert_eq!(order.last(), Some(&"activate"), "{order:?}");
        assert_eq!(order.iter().filter(|c| **c == "activate").count(), 1);
    }

    // Served from the data plane now, with the move on record.
    assert!(sessions::runs_on_data_plane(&cp, ORG, id).await.unwrap());
    assert!(!cp.db.dp_session_moving(&public).await.unwrap());
    let moved = cp.db.dp_session_move(&public).await.unwrap().unwrap();
    assert_eq!(moved.state, "done");
    assert!(moved.from_sequence.is_some());
    assert_eq!(
        moves::move_session(&cp, ORG, id, Duration::from_secs(5))
            .await
            .unwrap(),
        Moved::Skipped("already moved".into())
    );
}

#[tokio::test]
async fn a_session_in_a_turn_is_not_moved_and_an_org_moves_the_rest() {
    let (cp, seen, _) = control_plane().await;
    let idle = v1_session(&cp).await;
    let busy = v1_session(&cp).await;
    cp.db
        .set_session_status(ORG, busy.id, "waiting_for_tool_results")
        .await
        .unwrap();

    let outcomes = moves::move_org(&cp, ORG, false, Duration::from_secs(5))
        .await
        .unwrap();
    let of = |id| {
        outcomes
            .iter()
            .find(|(session, _)| *session == id)
            .map(|(_, outcome)| outcome.as_ref().unwrap())
    };
    assert!(matches!(of(idle.id), Some(Moved::Done(_))));
    let Some(Moved::Skipped(reason)) = of(busy.id) else {
        panic!("{outcomes:?}");
    };
    assert!(reason.contains("tool results"), "{reason}");
    // Nothing happened to the busy one: still v1, nothing sent.
    assert!(
        !sessions::runs_on_data_plane(&cp, ORG, busy.id)
            .await
            .unwrap()
    );
    assert!(commands(&seen, &busy.id.to_string(), "seed").is_empty());
}

#[tokio::test]
async fn a_batch_enables_v1_orgs_moves_their_sessions_and_leaves_other_planes_alone() {
    // First agent publication uses the process request context. Its persisted
    // link credentials must use that same application KEK, while the two
    // data planes still receive independent wrapping keys and tokens.
    let db = Arc::new(StorageBackend::test_database());
    let process_cp = ControlPlane::from_env(db.clone());
    let cp = ControlPlane::new(
        db,
        process_cp.encryption.clone(),
        Link {
            token: None,
            dp_key: Some(seal::random_key()),
        },
    );
    let (url, _) = stub().await;
    cp.db
        .dp_upsert_data_plane("dp-1", &url, &url)
        .await
        .unwrap();
    enable_org(&cp, ORG, "dp-1").await.unwrap();
    use base64::Engine as _;
    // Materialize the bootstrap authority before registering an independent plane.
    credentials::configure(
        &cp,
        "dp-1",
        credentials::CredentialInput {
            dp_key: base64::engine::general_purpose::STANDARD.encode(cp.link.dp_key.unwrap()),
            token: format!("first-{}", uuid::Uuid::new_v4()),
        },
    )
    .await
    .unwrap();
    assert!(
        credentials::link_for(&process_cp, "dp-1")
            .await
            .unwrap()
            .dp_key
            == cp.link.dp_key,
        "the first publisher opens the registered plane's own wrapping key"
    );
    let idle = v1_session(&cp).await;
    let first_key = cp
        .db
        .engine_agent_key(
            ORG,
            idle.harness_id.unwrap().uuid(),
            idle.agent_id.map(|id| id.uuid()),
        )
        .await
        .unwrap();
    assert!(
        cp.db
            .engine_agent_current(&first_key)
            .await
            .unwrap()
            .is_none()
    );
    // ORG is on dp-1 already; ORG + 1 is still v1; ORG + 2 is on dp-2.
    let v1_org = ORG + 1;
    let stub = cp.db.dp_data_plane("dp-1").await.unwrap().unwrap().url;
    cp.db
        .dp_upsert_data_plane("dp-2", &stub, &stub)
        .await
        .unwrap();
    credentials::configure(
        &cp,
        "dp-2",
        credentials::CredentialInput {
            dp_key: base64::engine::general_purpose::STANDARD.encode(seal::random_key()),
            token: format!("second-{}", uuid::Uuid::new_v4()),
        },
    )
    .await
    .unwrap();
    enable_org(&cp, ORG + 2, "dp-2").await.unwrap();

    let reports = moves::move_orgs(
        &cp,
        "dp-1",
        &[ORG, v1_org, ORG + 2],
        false,
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(reports.len(), 3);
    assert_eq!(
        (reports[0].moved, reports[0].enabled),
        (1, false),
        "{reports:?}"
    );
    assert!(reports[0].error.is_none(), "{reports:?}");
    assert!(
        sessions::runs_on_data_plane(&cp, ORG, idle.id)
            .await
            .unwrap()
    );
    // The v1 org is enabled on the plane (it had no sessions to move).
    assert!(reports[1].enabled, "{reports:?}");
    assert_eq!(
        cp.db.dp_org(v1_org).await.unwrap().unwrap().data_plane_id,
        "dp-1"
    );
    // The org on another plane is reported and not touched.
    assert!(
        reports[2].error.as_deref().unwrap().contains("dp-2"),
        "{reports:?}"
    );
    assert_eq!(
        cp.db.dp_org(ORG + 2).await.unwrap().unwrap().data_plane_id,
        "dp-2"
    );

    // Again: nothing left to move, nothing enabled twice.
    let again = moves::move_orgs(&cp, "dp-1", &[ORG, v1_org], false, Duration::from_secs(5)).await;
    assert!(
        again
            .iter()
            .all(|r| r.moved == 0 && !r.enabled && r.error.is_none()),
        "{again:?}"
    );
}

#[tokio::test]
async fn a_moving_session_refuses_messages_until_its_import_is_done() {
    let (cp, _, _) = control_plane().await;
    let session = v1_session(&cp).await;
    let public = session.id.to_string();
    assert!(
        cp.db
            .dp_begin_session_move(ORG, &public, "dp-1", "agent-key")
            .await
            .unwrap()
    );
    assert!(cp.db.dp_session_moving(&public).await.unwrap());
    assert!(
        sessions::runs_on_data_plane(&cp, ORG, session.id)
            .await
            .unwrap(),
        "its messages no longer reach the platform's workers"
    );
    // Switching again does nothing; the move resumes from where it stopped.
    assert!(
        !cp.db
            .dp_begin_session_move(ORG, &public, "dp-1", "agent-key")
            .await
            .unwrap()
    );
    assert!(matches!(
        moves::move_session(&cp, ORG, session.id, Duration::from_secs(5))
            .await
            .unwrap(),
        Moved::Done(_)
    ));
    assert!(!cp.db.dp_session_moving(&public).await.unwrap());
}

/// A batch resumes a move that stopped after its switch (the session then
/// refuses messages), and names each session it could not move with why.
/// On 2026-12-02 a blocked link left 120 sessions switched, and reruns
/// skipped them because they already had a data plane record.
#[tokio::test]
async fn a_session_the_data_plane_would_refuse_stays_on_v1_untouched() {
    let (cp, seen, _) = control_plane().await;
    let session = v1_session(&cp).await;
    let public = session.id.to_string();
    seen.lock().check_refused = Some("definition: unknown field `password`".into());

    // The check sees it first, and nothing moves.
    let checked = moves::check_org(&cp, ORG, false).await.unwrap();
    assert_eq!(checked.len(), 1);
    let refusal = checked[0].1.as_ref().unwrap_err().to_string();
    assert!(refusal.contains("unknown field `password`"), "{refusal}");

    let reports = moves::move_orgs(&cp, "dp-1", &[ORG], false, Duration::from_secs(5)).await;
    assert_eq!(
        (reports[0].moved, reports[0].refused, reports[0].failed),
        (0, 1, 0),
        "{reports:?}"
    );
    assert!(
        reports[0].failures[0].contains("refused") && reports[0].failures[0].contains("password"),
        "{reports:?}"
    );
    // Never switched: no move record, still v1, nothing created there.
    assert!(cp.db.dp_session_move(&public).await.unwrap().is_none());
    assert!(
        !sessions::runs_on_data_plane(&cp, ORG, session.id)
            .await
            .unwrap()
    );
    {
        let seen = seen.lock();
        assert!(seen.sessions.is_empty(), "nothing created");
        assert_eq!(seen.checks.len(), 2, "the check and the move both asked");
        assert_eq!(seen.checks[0]["id"], json!(public));
        assert_eq!(seen.checks[0]["importing"], json!(true));
    }

    // Fixed on the data plane's side: the next run moves it.
    seen.lock().check_refused = None;
    let reports = moves::move_orgs(&cp, "dp-1", &[ORG], false, Duration::from_secs(5)).await;
    assert_eq!(
        (reports[0].moved, reports[0].refused),
        (1, 0),
        "{reports:?}"
    );
}

#[tokio::test]
async fn a_move_settles_the_sandbox_v1_started() {
    let (cp, _, _) = control_plane().await;
    let session = v1_session(&cp).await;
    let template: crate::domains::sandbox_templates::record::SandboxTemplateSpec =
        serde_json::from_value(json!({"target": {"kind": "managed", "provider": "daytona"}}))
            .unwrap();
    let spec = crate::domains::sandbox_templates::resolution::resolve_spec(&template).unwrap();
    cp.db
        .pin_primary_sandbox(session.id, "managed", &spec)
        .await
        .unwrap();

    let moved = moves::move_session(&cp, ORG, session.id, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(matches!(moved, Moved::Done(_)), "{moved:?}");
    // The move looked at the v1 box and said what it did: here none ran.
    let sandbox = cp
        .db
        .get_primary_sandbox(session.id)
        .await
        .unwrap()
        .unwrap();
    let events = cp
        .db
        .list_sandbox_events(
            ORG,
            sandbox.id,
            chrono::Utc::now() - chrono::Duration::hours(1),
            chrono::Utc::now() + chrono::Duration::hours(1),
            10,
        )
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.actor == "move" && e.reason == "moved" && e.outcome == "skipped"),
        "{events:?}"
    );
}

/// Sessions moved before a move paused their v1 box are settled after the
/// fact; a session still on v1 keeps its box.
#[tokio::test]
async fn settle_moved_reaches_only_sessions_already_moved() {
    let (cp, _, _) = control_plane().await;
    let moved = v1_session(&cp).await;
    let outcome = moves::move_session(&cp, ORG, moved.id, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(matches!(outcome, Moved::Done(_)), "{outcome:?}");
    let staying = v1_session(&cp).await;
    let template: crate::domains::sandbox_templates::record::SandboxTemplateSpec =
        serde_json::from_value(json!({"target": {"kind": "managed", "provider": "daytona"}}))
            .unwrap();
    let spec = crate::domains::sandbox_templates::resolution::resolve_spec(&template).unwrap();
    // As an older move left it: the box record outlived the move.
    for session in [moved.id, staying.id] {
        cp.db
            .pin_primary_sandbox(session, "managed", &spec)
            .await
            .unwrap();
    }

    let outcomes = moves::settle_moved_sandboxes(&cp, ORG).await.unwrap();
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert_eq!(outcomes[0].0, moved.id.to_string());
    assert!(matches!(outcomes[0].1, Ok(false)), "{outcomes:?}");
    let sandbox = cp.db.get_primary_sandbox(moved.id).await.unwrap().unwrap();
    let events = cp
        .db
        .list_sandbox_events(
            ORG,
            sandbox.id,
            chrono::Utc::now() - chrono::Duration::hours(1),
            chrono::Utc::now() + chrono::Duration::hours(1),
            10,
        )
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.actor == "move" && e.reason == "moved"),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_batch_resumes_a_switched_move_and_says_why_one_failed() {
    let (cp, _, _) = control_plane().await;
    let session = v1_session(&cp).await;
    let public = session.id.to_string();
    assert!(
        cp.db
            .dp_begin_session_move(ORG, &public, "dp-1", "agent-key")
            .await
            .unwrap()
    );
    // A v1 session whose harness is gone cannot move.
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = None;
    let orphan = cp.db.create_session(row).await.unwrap();

    let reports = moves::move_orgs(&cp, "dp-1", &[ORG], false, Duration::from_secs(5)).await;
    assert_eq!((reports[0].moved, reports[0].failed), (1, 1), "{reports:?}");
    assert!(!cp.db.dp_session_moving(&public).await.unwrap());
    assert_eq!(reports[0].failures.len(), 1, "{reports:?}");
    let failure = &reports[0].failures[0];
    assert!(
        failure.starts_with(&orphan.id.to_string()) && failure.contains("no harness"),
        "{failure}"
    );
}

/// A fork of a v2 session gets its parent's files, as a v1 fork copies its
/// workspace: from one snapshot, or file by file past a snapshot's limit.
#[tokio::test]
async fn a_v2_forks_files_come_from_a_snapshot_or_file_by_file() {
    let (cp, seen, _) = control_plane().await;
    let now = chrono::Utc::now();
    let ids: Vec<String> = (0..3)
        .map(|_| everruns_contracts::typed_id::SessionId::new().to_string())
        .collect();
    for id in &ids {
        cp.db
            .dp_upsert_session_summary(crate::storage::DpSessionSummary {
                session_id: id,
                org_id: ORG,
                data_plane_id: "dp-1",
                agent_id: "agent",
                session_version: 0,
                title: "",
                status: "started",
                turns: 0,
                cost_micros: 0,
                created_at: now,
                last_activity_at: now,
            })
            .await
            .unwrap();
    }
    let plane = |id: &str| {
        let cp = cp.clone();
        let id = everruns_contracts::typed_id::SessionId::parse(id).unwrap();
        async move {
            crate::domains::data_plane::session_plane::SessionPlane::with(&cp, ORG, id)
                .await
                .unwrap()
                .unwrap()
        }
    };
    seen.lock().files.insert(
        ids[0].clone(),
        vec![
            json!({ "path": "/notes.md", "encoding": "text", "content": "# Notes", "readonly": false }),
            json!({ "path": "/data.bin", "encoding": "base64", "content": "/wD+", "readonly": true }),
        ],
    );
    let written = |session: &str| -> Vec<Value> {
        commands(&seen, session, "fs")
            .iter()
            .filter(|b| b["op"] == "seed")
            .flat_map(|b| b["files"].as_array().unwrap().clone())
            .collect()
    };

    let copied = moves::copy_files(&plane(&ids[0]).await, &plane(&ids[1]).await)
        .await
        .unwrap();
    assert_eq!(copied, 2);
    let child = written(&ids[1]);
    assert_eq!(child.len(), 2, "{child:?}");
    assert!(child.iter().any(|f| f["path"] == "/data.bin"
        && f["encoding"] == "base64"
        && f["is_readonly"] == true));

    seen.lock().snapshot_refused = true;
    let copied = moves::copy_files(&plane(&ids[0]).await, &plane(&ids[2]).await)
        .await
        .unwrap();
    assert_eq!(copied, 2, "file by file, the directory skipped");
    let child = written(&ids[2]);
    assert!(
        child
            .iter()
            .any(|f| f["path"] == "/notes.md" && f["content"] == "# Notes")
    );
    assert!(
        child
            .iter()
            .any(|f| f["path"] == "/data.bin" && f["is_readonly"] == true)
    );
}

/// Set `session`'s v1 turn state: its status, and an actor runnable since
/// `ago` (none with `None`), leased by a live worker with `leased`. Nothing
/// touched the session for `ago` either.
async fn v1_turn(
    cp: &ControlPlane,
    session: SessionId,
    status: &str,
    ago: Option<chrono::TimeDelta>,
    leased: bool,
) {
    let pool = cp.db.pool();
    let at = chrono::Utc::now() - ago.unwrap_or_default();
    sqlx::query("ALTER TABLE sessions DISABLE TRIGGER update_sessions_updated_at")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET status = $2, updated_at = $3 WHERE id = $1")
        .bind(session)
        .bind(status)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE sessions ENABLE TRIGGER update_sessions_updated_at")
        .execute(pool)
        .await
        .unwrap();
    if ago.is_some() {
        sqlx::query(
            "INSERT INTO session_actors
                    (session_id, org_id, runnable_since, inbox_seq, lease_holder, lease_expires_at)
             VALUES ($1, $2, $3, 1, $4, $5)",
        )
        .bind(session)
        .bind(ORG)
        .bind(at)
        .bind(leased.then_some("worker-1"))
        .bind(leased.then(|| chrono::Utc::now() + chrono::TimeDelta::minutes(5)))
        .execute(pool)
        .await
        .unwrap();
    }
}

/// The event service and the logged-reasons memory a retirement run takes.
fn retirement(cp: &ControlPlane) -> (crate::services::EventService, super::retire_v1::Progress) {
    (
        crate::services::EventService::new(
            cp.db.clone(),
            crate::live_updates::event_delivery::EventDelivery::in_memory(),
        ),
        Default::default(),
    )
}

/// The v1 retirement job (`retire_v1`): what v1 still holds moves to v2 on
/// its own. A turn no worker will finish is ended first, with the cancel a
/// person would record; a turn a worker holds, one that may still start,
/// and one waiting on tool results wait; archived sessions stay; an org on
/// no data plane is placed on the default one; a second run finds nothing.
#[tokio::test]
async fn the_v1_retirement_job_moves_what_v1_still_holds() {
    use crate::domains::data_plane::default_plane::DefaultDataPlane;
    use crate::domains::data_plane::retire_v1;
    let (cp, _, _) = control_plane().await;
    let url = cp.db.dp_data_plane("dp-1").await.unwrap().unwrap().url;
    let plane = DefaultDataPlane {
        id: "dp-1".into(),
        url,
    };
    let (events, seen) = retirement(&cp);
    let idle = v1_session(&cp).await.id;
    let stranded = v1_session(&cp).await.id;
    v1_turn(
        &cp,
        stranded,
        "active",
        Some(chrono::TimeDelta::minutes(10)),
        false,
    )
    .await;
    let held = v1_session(&cp).await.id;
    v1_turn(
        &cp,
        held,
        "active",
        Some(chrono::TimeDelta::minutes(10)),
        true,
    )
    .await;
    let fresh = v1_session(&cp).await.id;
    v1_turn(&cp, fresh, "active", Some(chrono::TimeDelta::zero()), false).await;
    let parked = v1_session(&cp).await.id;
    v1_turn(&cp, parked, "waiting_for_tool_results", None, false).await;
    let archived = v1_session(&cp).await.id;
    sqlx::query("UPDATE sessions SET archived_at = now() WHERE id = $1")
        .bind(archived)
        .execute(cp.db.pool())
        .await
        .unwrap();
    // An org on no data plane, sent back by the retired `to-v1`.
    let returned = ORG + 1;
    let original = enable_org(&cp, returned, "dp-1").await.unwrap();
    outbox::deliver(&cp, &original, cp.db.dp_epoch().await.unwrap())
        .await
        .unwrap();
    sqlx::query("UPDATE dp_orgs SET returned_at = now() WHERE org_id = $1")
        .bind(returned)
        .execute(cp.db.pool())
        .await
        .unwrap();
    assert!(cp.db.dp_org(returned).await.unwrap().is_none());
    let on_v1 = cp.db.dp_orgs_on_v1(0, 1000).await.unwrap();
    assert!(
        on_v1.contains(&ORG) && on_v1.contains(&returned),
        "{on_v1:?}"
    );

    // A continuously waiting first page cannot hide the next org.
    let first = cp.db.dp_orgs_on_v1(0, 1).await.unwrap()[0];
    assert_eq!(cp.db.dp_orgs_on_v1(first, 1).await.unwrap(), vec![on_v1[1]]);
    assert_eq!(
        cp.db
            .dp_orgs_on_v1(*on_v1.last().unwrap(), 1)
            .await
            .unwrap(),
        vec![first]
    );

    let done = retire_v1::run(&cp, &plane, &events, Duration::from_secs(60), &seen)
        .await
        .unwrap();
    assert_eq!(
        (done.moved, done.ended, done.waiting),
        (2, 1, 3),
        "{done:?}"
    );
    assert!(done.enabled >= 1 && done.failed == 0, "{done:?}");
    let on_plane = |id| sessions::runs_on_data_plane(&cp, ORG, id);
    assert!(on_plane(idle).await.unwrap());
    assert!(on_plane(stranded).await.unwrap());
    for id in [held, fresh, parked, archived] {
        assert!(!on_plane(id).await.unwrap(), "{id} stays on v1");
    }
    let reactivated = cp.db.dp_org(returned).await.unwrap().unwrap();
    assert_eq!(reactivated.data_plane_id, "dp-1");
    assert_eq!(reactivated.data_key_id, original.data_key_id);
    assert_eq!(reactivated.data_key_encrypted, original.data_key_encrypted);
    // The stranded turn was ended as a person's cancel would end it.
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT event_type FROM events WHERE session_id = $1 ORDER BY sequence")
            .bind(stranded)
            .fetch_all(cp.db.pool())
            .await
            .unwrap();
    assert!(
        kinds.iter().any(|k| k == "turn.cancelled") && kinds.iter().any(|k| k == "session.idled"),
        "{kinds:?}"
    );

    // The worker's turn ends; the next run moves it, and nothing else.
    sqlx::query("DELETE FROM session_actors WHERE session_id = $1")
        .bind(held)
        .execute(cp.db.pool())
        .await
        .unwrap();
    cp.db.set_session_status(ORG, held, "idle").await.unwrap();
    let again = retire_v1::run(&cp, &plane, &events, Duration::from_secs(60), &seen)
        .await
        .unwrap();
    assert_eq!(
        (again.moved, again.ended, again.enabled),
        (1, 0, 0),
        "{again:?}"
    );
    assert!(on_plane(held).await.unwrap());
}

/// A run stops taking work at its budget and leaves the rest for the next.
#[tokio::test]
async fn a_v1_retirement_run_stops_at_its_budget() {
    use crate::domains::data_plane::default_plane::DefaultDataPlane;
    use crate::domains::data_plane::retire_v1;
    let (cp, _, _) = control_plane().await;
    let url = cp.db.dp_data_plane("dp-1").await.unwrap().unwrap().url;
    let plane = DefaultDataPlane {
        id: "dp-1".into(),
        url,
    };
    let (events, seen) = retirement(&cp);
    let idle = v1_session(&cp).await.id;
    let done = retire_v1::run(&cp, &plane, &events, Duration::ZERO, &seen)
        .await
        .unwrap();
    assert!(done.out_of_time && done.moved == 0, "{done:?}");
    assert!(!sessions::runs_on_data_plane(&cp, ORG, idle).await.unwrap());
}
