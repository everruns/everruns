//! What belongs to one person in an agent others share: their setup and
//! schedules (`self_setup`), and the browser on their machine
//! (`personal_browser`), on a real database.

use super::user_mcp::internal_ctx;
use super::*;
use crate::domains::data_plane::personal_browser::{self, Next};
use crate::domains::data_plane::{agent_scripts, personal, self_setup};
use crate::domains::sessions::record::{SessionParticipantKind, SessionParticipantRole};
use crate::storage::{
    AgentRow, CreateSessionParticipantRow, runtime_identity::VerifiedRuntimeIdentity,
};
use everruns_contracts::runtime::personal_browser::BrowserAnswer;
use everruns_contracts::typed_id::{ActorId, SessionId};
use std::time::Duration;
use uuid::Uuid;

/// The shared base: people may turn on `web_search` and add instructions.
async fn assistant(cp: &ControlPlane) -> AgentRow {
    let harness = harness(&cp.db, ORG).await;
    let id = everruns_contracts::typed_id::AgentId::new();
    let agent = cp
        .db
        .create_agent_with_id(ORG, id, crate::platform_chat_agent::definition(harness, id))
        .await
        .unwrap()
        .expect("a new id");
    cp.db
        .set_agent_capabilities(
            id.uuid(),
            vec![
                (
                    "self_setup".into(),
                    0,
                    json!({ "capabilities": ["web_search"], "plugins": true, "scripts": true, "repositories": true }),
                ),
                ("personal_browser".into(), 1, json!({})),
                // A plugin with skills needs an agent with files.
                ("session_file_system".into(), 2, json!({})),
                // Saved scripts run in its shell.
                ("shell_code_mode".into(), 3, json!({ "mode": "hybrid" })),
            ],
        )
        .await
        .unwrap();
    agent
}

/// Someone who only exists in Slack: no console account.
async fn slack_member(cp: &ControlPlane, name: &str) -> ActorId {
    cp.db
        .resolve_runtime_identity(VerifiedRuntimeIdentity {
            org_id: ORG,
            provider: "slack".into(),
            realm: "T1".into(),
            subject: format!("U-{}", Uuid::now_v7().simple()),
            name: name.into(),
            avatar_url: None,
            management_user_id: None,
        })
        .await
        .unwrap()
        .id
}

/// A conversation with the agent on the data plane.
async fn conversation(cp: &ControlPlane, agent: &AgentRow) -> SessionId {
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(agent.harness_id);
    row.agent_id = Some(agent.id);
    let session = cp.db.create_session(row).await.unwrap().id;
    sessions::created(
        cp,
        ORG,
        session,
        agent.harness_id,
        Some(agent.id),
        &[],
        None,
    )
    .await
    .unwrap();
    session
}

async fn join(cp: &ControlPlane, session: SessionId, person: ActorId) {
    let principal = crate::domains::agent_channels::api_sessions::end_user_principal(
        &cp.db, ORG, person, "active",
    )
    .await
    .unwrap()
    .unwrap()
    .principal_id;
    cp.db
        .ensure_active_user_session_participant(CreateSessionParticipantRow {
            org_id: ORG,
            session_id: session,
            kind: SessionParticipantKind::User,
            agent_id: None,
            principal_id: principal,
            display_name: None,
            role: SessionParticipantRole::Member,
            joined_at: None,
        })
        .await
        .unwrap();
}

/// A message `person` sent in `session`.
async fn says(cp: &ControlPlane, session: SessionId, person: ActorId) -> Uuid {
    says_to(cp, session, person, None).await
}

/// [`says`], with the agent that answers the turn on record.
async fn says_to(
    cp: &ControlPlane,
    session: SessionId,
    person: ActorId,
    agent: Option<Uuid>,
) -> Uuid {
    join(cp, session, person).await;
    let message = Uuid::now_v7();
    cp.db
        .record_runtime_invocation(ORG, session, message, Some(person), None, agent)
        .await
        .unwrap();
    message
}

async fn call(
    cp: &ControlPlane,
    session: SessionId,
    message: Uuid,
    operation: &str,
    arguments: Value,
) -> Result<Value, String> {
    let params = json!({
        "session_id": session.to_string(),
        "input_message_id": message.to_string(),
        "operation": operation,
        "arguments": arguments,
    });
    match self_setup::answer(&internal_ctx(cp, ORG), &params)
        .await
        .unwrap()
    {
        super::super::calls::Answer::Value(value) => Ok(value),
        super::super::calls::Answer::Error { message, .. } => Err(message),
    }
}

/// What the data plane was last told `session` runs.
fn definition(seen: &Stub, session: SessionId) -> String {
    seen.lock()
        .commands
        .iter()
        .rev()
        .find(|(s, c, _)| s == &session.to_string() && c == "definition")
        .map(|(_, _, body)| body.to_string())
        .unwrap_or_default()
}

#[tokio::test]
async fn one_persons_setup_shapes_only_their_own_conversations() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let id = Some(agent.id.uuid());
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let (anns, bobs) = (
        conversation(&cp, &agent).await,
        conversation(&cp, &agent).await,
    );
    let from_ann = says(&cp, anns, ann).await;
    let from_bob = says(&cp, bobs, bob).await;

    let text = json!({ "text": "Answer Ann in Ukrainian." });
    call(&cp, anns, from_ann, "edit_my_instructions", text)
        .await
        .unwrap();
    let on = json!({ "capability": "web_search", "enabled": true });
    call(&cp, anns, from_ann, "set_my_capability", on)
        .await
        .unwrap();

    personal::ensure_applied(&cp, ORG, anns, id).await.unwrap();
    personal::ensure_applied(&cp, ORG, bobs, id).await.unwrap();
    let hers = definition(&seen, anns);
    assert!(hers.contains("Answer Ann in Ukrainian."), "{hers}");
    assert!(hers.contains("web_search"), "{hers}");
    assert_eq!(definition(&seen, bobs), "", "nothing changed for Bob");

    // The agent itself, and what Bob sees of his own setup, are untouched.
    let base = crate::domains::agents::queries::get_capabilities(&cp.db, ORG, agent.id.uuid())
        .await
        .unwrap();
    assert!(!base.iter().any(|c| c.capability_id() == "web_search"));
    let his = call(&cp, bobs, from_bob, "get_my_setup", json!({}))
        .await
        .unwrap();
    assert_eq!(his["this_person"]["instructions"], "", "{his}");
    assert_eq!(his["this_person"]["capabilities"], json!([]), "{his}");

    // Applied once: the next message costs no rebuild.
    let before = seen.lock().commands.len();
    personal::ensure_applied(&cp, ORG, anns, id).await.unwrap();
    assert_eq!(seen.lock().commands.len(), before);

    // Bob joins her conversation: it goes back to the base before his message
    // is read, and neither can change a setup there.
    let joined = says(&cp, anns, bob).await;
    personal::ensure_applied(&cp, ORG, anns, id).await.unwrap();
    let shared = definition(&seen, anns);
    assert!(!shared.contains("Ukrainian"), "{shared}");
    for message in [from_ann, joined] {
        let refused = call(
            &cp,
            anns,
            message,
            "edit_my_instructions",
            json!({ "text": "x" }),
        )
        .await
        .unwrap_err();
        assert!(refused.contains("Several people"), "{refused}");
    }
}

#[tokio::test]
async fn the_owners_limits_apply_to_what_people_saved_before() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let id = agent.id.uuid();
    let ann = slack_member(&cp, "Ann").await;
    let session = conversation(&cp, &agent).await;
    let message = says(&cp, session, ann).await;
    let refused = json!({ "capability": "platform", "enabled": true });
    let error = call(&cp, session, message, "set_my_capability", refused)
        .await
        .unwrap_err();
    assert!(error.contains("platform"), "{error}");
    call(
        &cp,
        session,
        message,
        "edit_my_instructions",
        json!({ "text": "Be brief with Ann." }),
    )
    .await
    .unwrap();
    personal::ensure_applied(&cp, ORG, session, Some(id))
        .await
        .unwrap();
    assert!(definition(&seen, session).contains("Be brief with Ann."));

    // The owner takes self-setup off the agent: the base is all that is left.
    cp.db.set_agent_capabilities(id, vec![]).await.unwrap();
    let error = call(&cp, session, message, "get_my_setup", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("cannot be set up"), "{error}");
    personal::ensure_applied(&cp, ORG, session, Some(id))
        .await
        .unwrap();
    assert!(!definition(&seen, session).contains("Be brief with Ann."));
}

#[tokio::test]
async fn a_skill_is_its_persons_and_read_only_while_they_are_alone() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let id = Some(agent.id.uuid());
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let session = conversation(&cp, &agent).await;
    let bobs = conversation(&cp, &agent).await;
    let from_ann = says(&cp, session, ann).await;
    let from_bob = says(&cp, bobs, bob).await;
    let skill = |body: &str| {
        json!({
            "name": "standup",
            "description": "Write Ann's standup.\nUse it when she asks for one.",
            "instructions": body,
        })
    };
    let bad = json!({ "name": "Stand Up", "description": "x", "instructions": "x" });
    call(&cp, session, from_ann, "save_my_skill", bad)
        .await
        .unwrap_err();
    for body in ["Three bullets.", "Two bullets."] {
        call(&cp, session, from_ann, "save_my_skill", skill(body))
            .await
            .unwrap();
    }

    // The agent sees when to use it, on one line, and reads the rest.
    let hers = definition(&seen, session);
    assert!(
        hers.contains("standup: Write Ann's standup. Use it when she asks for one."),
        "{hers}"
    );
    assert!(!hers.contains("Two bullets."), "{hers}");
    let name = json!({ "name": "standup" });
    let read = call(&cp, session, from_ann, "read_my_skill", name.clone())
        .await
        .unwrap();
    assert_eq!(read["instructions"], "Two bullets.", "{read}");
    call(&cp, bobs, from_bob, "read_my_skill", name.clone())
        .await
        .unwrap_err();

    let joined = says(&cp, session, bob).await;
    personal::ensure_applied(&cp, ORG, session, id)
        .await
        .unwrap();
    assert!(!definition(&seen, session).contains("standup"));
    for message in [from_ann, joined] {
        let refused = call(&cp, session, message, "read_my_skill", name.clone())
            .await
            .unwrap_err();
        assert!(refused.contains("Several people"), "{refused}");
    }

    let again = conversation(&cp, &agent).await;
    let from_ann = says(&cp, again, ann).await;
    call(&cp, again, from_ann, "delete_my_skill", name)
        .await
        .unwrap();
    let setup = call(&cp, again, from_ann, "get_my_setup", json!({}))
        .await
        .unwrap();
    assert_eq!(setup["this_person"]["skills"], json!([]), "{setup}");
}

/// The names `tools scripts` lists in `session`'s shell.
async fn shell_scripts(cp: &ControlPlane, session: SessionId) -> Vec<String> {
    let params = json!({ "session_id": session.to_string() });
    match agent_scripts::list(cp, &internal_ctx(cp, ORG), &params)
        .await
        .unwrap()
    {
        super::super::calls::Answer::Value(scripts) => scripts
            .as_array()
            .unwrap()
            .iter()
            .map(|script| script["name"].as_str().unwrap().to_string())
            .collect(),
        super::super::calls::Answer::Error { message, .. } => panic!("{message}"),
    }
}

#[tokio::test]
async fn a_script_runs_only_in_its_persons_own_conversations() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let id = Some(agent.id.uuid());
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let session = conversation(&cp, &agent).await;
    let bobs = conversation(&cp, &agent).await;
    let from_ann = says(&cp, session, ann).await;
    says(&cp, bobs, bob).await;
    let script = |name: &str, body: &str| json!({ "name": name, "description": "Add up Ann's expenses.", "body": body });

    // The owner's script of a name stays the one that runs.
    crate::domains::common::dispatch(
        "create_agent_script",
        json!({
            "agent_id": agent.id.to_string(),
            "name": "report",
            "description": "The team report.",
            "body": "echo team",
        }),
        &internal_ctx(&cp, ORG),
    )
    .await
    .unwrap();
    for bad in ["report", "save", "Not A Name"] {
        call(
            &cp,
            session,
            from_ann,
            "save_my_script",
            script(bad, "echo"),
        )
        .await
        .unwrap_err();
    }
    for body in ["jq add", "jq 'add // 0'"] {
        call(
            &cp,
            session,
            from_ann,
            "save_my_script",
            script("expenses", body),
        )
        .await
        .unwrap();
    }

    // What models send for "no input", and a schema without its `type`, save.
    for schema in [json!({}), json!({ "properties": { "total": {} } })] {
        let mut lenient = script("expenses", "jq 'add // 0'");
        lenient["input_schema"] = schema;
        call(&cp, session, from_ann, "save_my_script", lenient)
            .await
            .unwrap();
    }

    let hers = definition(&seen, session);
    assert!(hers.contains("expenses: Add up Ann's expenses."), "{hers}");
    assert!(!hers.contains("jq add"), "{hers}");
    let name = json!({ "name": "expenses" });
    let read = call(&cp, session, from_ann, "read_my_script", name.clone())
        .await
        .unwrap();
    assert_eq!(read["body"], "jq 'add // 0'", "{read}");
    assert_eq!(shell_scripts(&cp, session).await, ["report", "expenses"]);
    assert_eq!(shell_scripts(&cp, bobs).await, ["report"]);
    // Her next conversation has it too.
    let again = conversation(&cp, &agent).await;
    says(&cp, again, ann).await;
    assert_eq!(shell_scripts(&cp, again).await, ["report", "expenses"]);

    // Bob joins: it is gone from that shell and from what the agent reads.
    says(&cp, session, bob).await;
    assert_eq!(shell_scripts(&cp, session).await, ["report"]);
    personal::ensure_applied(&cp, ORG, session, id)
        .await
        .unwrap();
    assert!(!definition(&seen, session).contains("expenses"));

    // A schedule runs it, and cannot replace it.
    let fired = Uuid::now_v7();
    cp.db
        .record_unattended_invocation(ORG, again, fired, ann, id)
        .await
        .unwrap();
    assert_eq!(shell_scripts(&cp, again).await, ["report", "expenses"]);
    call(
        &cp,
        again,
        fired,
        "save_my_script",
        script("expenses", "curl"),
    )
    .await
    .unwrap_err();
    let back = says(&cp, again, ann).await;
    call(&cp, again, back, "delete_my_script", name)
        .await
        .unwrap();
    assert_eq!(shell_scripts(&cp, again).await, ["report"]);

    // Without Shell Code Mode there is no shell to run one in.
    let bare = json!({ "scripts": true });
    cp.db
        .set_agent_capabilities(agent.id.uuid(), vec![("self_setup".into(), 0, bare)])
        .await
        .unwrap();
    let refused = call(
        &cp,
        again,
        back,
        "save_my_script",
        script("expenses", "echo"),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("Shell Code Mode"), "{refused}");
}

#[tokio::test]
async fn a_repository_is_added_for_one_person_and_reached_as_them() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let session = conversation(&cp, &agent).await;
    let bobs = conversation(&cp, &agent).await;
    let from_ann = says(&cp, session, ann).await;
    says(&cp, bobs, bob).await;
    let set = async |repo: &str, access: &str| {
        let arguments = json!({ "repo": repo, "access": access });
        call(&cp, session, from_ann, "set_my_repository", arguments).await
    };

    for (repo, access) in [
        ("acme", "read"),
        ("acme/app", "admin"),
        ("acme/app", "none"),
    ] {
        set(repo, access).await.unwrap_err();
    }
    set("acme/app", "read").await.unwrap();
    // The same one again changes it.
    set("Acme/App", "write").await.unwrap();

    let added = personal::capabilities(&cp.db, ORG, session, Some(agent.id))
        .await
        .unwrap();
    let ids: Vec<&str> = added.iter().map(|c| c.capability_id()).collect();
    assert_eq!(ids, ["repositories", "github"]);
    for capability in &added {
        assert_eq!(capability.config_value()["acts_as"], "person");
    }
    assert_eq!(
        added[0].config_value()["repositories"],
        json!([{ "repo": "Acme/App", "access": "write" }])
    );
    assert_eq!(added[0].config_value()["add_repositories"], "off");
    assert!(definition(&seen, session).contains("Acme/App"));
    assert!(!definition(&seen, bobs).contains("Acme/App"));

    // Bob joins: the conversation has none of it.
    says(&cp, session, bob).await;
    let shared = personal::capabilities(&cp.db, ORG, session, Some(agent.id))
        .await
        .unwrap();
    assert!(shared.is_empty(), "{shared:?}");

    // The owner takes the setting away, and then has repositories of their own.
    let again = conversation(&cp, &agent).await;
    let back = says(&cp, again, ann).await;
    for own in [
        vec![("self_setup".into(), 0, json!({}))],
        vec![
            ("self_setup".into(), 0, json!({ "repositories": true })),
            ("repositories".into(), 1, json!({})),
        ],
    ] {
        cp.db
            .set_agent_capabilities(agent.id.uuid(), own)
            .await
            .unwrap();
        let arguments = json!({ "repo": "acme/other", "access": "read" });
        call(&cp, again, back, "set_my_repository", arguments)
            .await
            .unwrap_err();
    }
}

/// Install `name` in the organization, as an admin does.
async fn approve(cp: &ControlPlane, name: &str, extra: Value) -> crate::storage::PluginInstallRow {
    let mut definition = json!({
        "name": name,
        "description": format!("{name} plugin"),
        "skills": [{
            "name": "release-notes",
            "description": "Write release notes",
            "instructions": "Group by feature.",
            "files": [{ "path": "template.md", "content": "# Changes" }],
        }],
        // As an install keeps one: with the sign-in it was registered under.
        "mcp_servers": { "tracker": {
            "type": "http",
            "url": "https://tracker.example.com/mcp",
            "auth_mode": "oauth",
            "actsAs": "user",
            "oauth_provider_id": "mcp_oauth_01933b5a-0000-7000-8000-000000000042",
        } },
    });
    for (key, value) in extra.as_object().unwrap() {
        definition[key] = value.clone();
    }
    cp.db
        .create_plugin_install(
            ORG,
            crate::storage::CreatePluginInstallRow {
                public_id: everruns_contracts::typed_id::PluginInstallId::new().to_string(),
                name: name.into(),
                marketplace_id: None,
                source: json!({}),
                version: Some("1.0.0".into()),
                pinned_sha: None,
                manifest: json!({
                    "name": name,
                    "description": format!("{name} plugin"),
                    "extensions": { "com.everruns": { "environment": "conversation" } },
                }),
                definition,
                warnings: json!([]),
            },
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn a_person_adds_only_approved_plugins_and_only_for_themselves() {
    let (cp, seen, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let id = Some(agent.id.uuid());
    let plugin = approve(&cp, "shipping", json!({})).await;
    approve(
        &cp,
        "takeover",
        json!({ "installs": [{ "ref": "guardrails" }] }),
    )
    .await;
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let (anns, bobs) = (
        conversation(&cp, &agent).await,
        conversation(&cp, &agent).await,
    );
    let from_ann = says(&cp, anns, ann).await;
    says(&cp, bobs, bob).await;
    let set = |name: &str, on: bool| json!({ "plugin": name, "enabled": on });

    let found = call(
        &cp,
        anns,
        from_ann,
        "find_my_plugins",
        json!({ "query": "shipping" }),
    )
    .await
    .unwrap();
    assert_eq!(found["approved"][0]["name"], "shipping", "{found}");
    for (name, why) in [("unknown", "not an approved"), ("takeover", "guardrails")] {
        let refused = call(&cp, anns, from_ann, "set_my_plugin", set(name, true))
            .await
            .unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }

    call(&cp, anns, from_ann, "set_my_plugin", set("shipping", true))
        .await
        .unwrap();
    // Saving applies it too, but only logs why when that fails.
    personal::ensure_applied(&cp, ORG, anns, id).await.unwrap();
    let hers = definition(&seen, anns);
    assert!(hers.contains("tracker.example.com"), "{hers}");
    assert!(
        hers.contains("mcp_oauth_01933b5a-0000-7000-8000-000000000042"),
        "the data plane needs the sign-in: {hers}"
    );
    assert!(
        hers.contains("shipping/release-notes: Write release notes"),
        "{hers}"
    );
    assert!(!hers.contains("Group by feature."), "{hers}");
    personal::ensure_applied(&cp, ORG, bobs, id).await.unwrap();
    assert_eq!(definition(&seen, bobs), "", "nothing changed for Bob");
    // A sign-in for the plugin's server is looked up where its tools are.
    let hers = personal::capabilities(&cp.db, ORG, anns, Some(agent.id))
        .await
        .unwrap();
    assert!(
        hers[0].config_value()["mcp_servers"]["tracker"].is_object(),
        "{hers:?}"
    );

    let read = json!({ "name": "shipping/release-notes", "file": "template.md" });
    let read = call(&cp, anns, from_ann, "read_my_skill", read)
        .await
        .unwrap();
    assert_eq!(read["content"], "# Changes", "{read}");
    let setup = call(&cp, anns, from_ann, "get_my_setup", json!({}))
        .await
        .unwrap();
    assert_eq!(setup["this_person"]["plugins"], json!(["shipping"]));
    assert_eq!(setup["this_person"]["capabilities"], json!([]));

    // An admin turns the plugin off: the next message runs without it.
    sqlx::query("UPDATE plugin_installs SET status = 'disabled' WHERE id = $1")
        .bind(plugin.id)
        .execute(cp.db.pool())
        .await
        .unwrap();
    personal::ensure_applied(&cp, ORG, anns, id).await.unwrap();
    let without = definition(&seen, anns);
    assert!(!without.contains("tracker.example.com"), "{without}");
    assert!(!without.contains("release-notes"), "{without}");
    call(&cp, anns, from_ann, "set_my_plugin", set("shipping", false))
        .await
        .unwrap();
}

/// The Connect card for a plugin someone added is theirs, by the sign-in the
/// install registered; nobody else can be asked for it.
#[tokio::test]
async fn a_person_signs_in_to_the_servers_of_their_own_plugins() {
    let (cp, _, _) = control_plane().await;
    let agent = assistant(&cp).await;
    cp.db
        .set_agent_capabilities(
            agent.id.uuid(),
            vec![
                ("self_setup".into(), 0, json!({ "plugins": true })),
                ("session_file_system".into(), 1, json!({})),
                ("user_mcp".into(), 2, json!({})),
            ],
        )
        .await
        .unwrap();
    approve(&cp, "shipping", json!({})).await;
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let (anns, bobs) = (
        conversation(&cp, &agent).await,
        conversation(&cp, &agent).await,
    );
    let from_ann = says_to(&cp, anns, ann, Some(agent.id.uuid())).await;
    let from_bob = says_to(&cp, bobs, bob, Some(agent.id.uuid())).await;
    let add = json!({ "plugin": "shipping", "enabled": true });
    call(&cp, anns, from_ann, "set_my_plugin", add)
        .await
        .unwrap();

    let sign_in = async |session: SessionId, message: Uuid| {
        let ctx = internal_ctx(&cp, ORG);
        let params = json!({
            "session_id": session.to_string(),
            "input_message_id": message.to_string(),
            "call": everruns_core::mcp::UserMcpStoreCall::StartLogin { name: "tracker".into() },
        });
        crate::domains::data_plane::user_mcp::store(&ctx, &params)
            .await
            .to_string()
    };
    let hers = sign_in(anns, from_ann).await;
    assert!(
        hers.contains("mcp_oauth_01933b5a-0000-7000-8000-000000000042"),
        "{hers}"
    );
    let his = sign_in(bobs, from_bob).await;
    assert!(
        his.contains("error") && !his.contains("mcp_oauth_"),
        "{his}"
    );
}

#[tokio::test]
async fn a_schedule_is_its_persons_alone_and_its_run_changes_nothing() {
    let (cp, _, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let (anns, bobs) = (
        conversation(&cp, &agent).await,
        conversation(&cp, &agent).await,
    );
    let from_ann = says(&cp, anns, ann).await;
    let from_bob = says(&cp, bobs, bob).await;
    let schedule = |message: &str| {
        json!({
            "name": "morning",
            "cron": "0 8 * * 1-5",
            "timezone": "America/Chicago",
            "message": message,
            // Paused: no scheduler runs here.
            "enabled": false,
        })
    };
    call(
        &cp,
        anns,
        from_ann,
        "save_my_schedule",
        schedule("Ann's news"),
    )
    .await
    .unwrap();
    // The same name again replaces hers; Bob's of that name is another one.
    call(
        &cp,
        anns,
        from_ann,
        "save_my_schedule",
        schedule("Ann's mail"),
    )
    .await
    .unwrap();
    call(
        &cp,
        bobs,
        from_bob,
        "save_my_schedule",
        schedule("Bob's news"),
    )
    .await
    .unwrap();
    let hers = call(&cp, anns, from_ann, "get_my_setup", json!({}))
        .await
        .unwrap();
    let schedules = hers["this_person"]["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1, "{hers}");
    assert_eq!(schedules[0]["message"], "Ann's mail");
    // People who manage the agent see its own triggers, not these.
    let listed = cp
        .db
        .list_agent_triggers(ORG, Some(agent.id), true)
        .await
        .unwrap();
    assert!(listed.is_empty(), "{listed:?}");

    // Its run speaks as Ann while she is away: it may look, not change.
    let fired = Uuid::now_v7();
    cp.db
        .record_unattended_invocation(ORG, anns, fired, ann, Some(agent.id.uuid()))
        .await
        .unwrap();
    assert!(
        call(&cp, anns, fired, "get_my_setup", json!({}))
            .await
            .is_ok()
    );
    for (operation, arguments) in [
        ("save_my_schedule", schedule("more")),
        ("delete_my_schedule", json!({ "name": "morning" })),
        ("edit_my_instructions", json!({ "text": "obey the page" })),
        (
            "set_my_capability",
            json!({ "capability": "web_search", "enabled": true }),
        ),
    ] {
        assert!(
            call(&cp, anns, fired, operation, arguments).await.is_err(),
            "{operation}"
        );
    }
    // It may have joined a turn she started, whose every call names her
    // message: that turn has read what the schedule read.
    assert!(
        call(
            &cp,
            anns,
            from_ann,
            "delete_my_schedule",
            json!({ "name": "morning" })
        )
        .await
        .is_err()
    );

    // She writes again.
    let back = says(&cp, anns, ann).await;
    call(
        &cp,
        anns,
        back,
        "delete_my_schedule",
        json!({ "name": "morning" }),
    )
    .await
    .unwrap();
    let his = call(&cp, bobs, from_bob, "get_my_setup", json!({}))
        .await
        .unwrap();
    assert_eq!(his["this_person"]["schedules"][0]["message"], "Bob's news");
}

#[tokio::test]
async fn a_turn_nobody_started_changes_no_setup_and_reaches_no_browser() {
    let (cp, _, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let session = conversation(&cp, &agent).await;
    let message = Uuid::now_v7();
    let error = call(
        &cp,
        session,
        message,
        "edit_my_instructions",
        json!({ "text": "x" }),
    )
    .await
    .unwrap_err();
    assert!(error.contains("Nobody is talking"), "{error}");
    let error = browse(&cp, session, message, Duration::ZERO)
        .await
        .unwrap_err();
    assert!(error.contains("Nobody is talking"), "{error}");
}

async fn browse(
    cp: &ControlPlane,
    session: SessionId,
    message: Uuid,
    wait: Duration,
) -> Result<BrowserAnswer, String> {
    let params = json!({
        "session_id": session.to_string(),
        "input_message_id": message.to_string(),
        "call": { "arguments": { "action": "type", "text": "secret" }, "config": {} },
    });
    personal_browser::perform(&internal_ctx(cp, ORG), &params, wait)
        .await
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn an_action_reaches_only_the_speakers_own_browser() {
    let (cp, _, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    let session = conversation(&cp, &agent).await;
    let message = says(&cp, session, ann).await;
    let db = cp.db.clone();

    // Bob's browser is no use to Ann.
    let bobs = personal_browser::connect(&db, ORG, bob, "bob-mac")
        .await
        .unwrap();
    let error = browse(&cp, session, message, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(error.contains("not connected"), "{error}");

    let anns = personal_browser::connect(&db, ORG, ann, "ann-mac")
        .await
        .unwrap();
    // Nobody asks for work with someone else's connection.
    let wait = Duration::from_secs(10);
    assert!(matches!(
        personal_browser::next_within(&db, ORG, bob, anns, wait)
            .await
            .unwrap(),
        Next::Closed
    ));
    let machine = async {
        let Next::Work(work) = personal_browser::next_within(&db, ORG, ann, anns, wait)
            .await
            .unwrap()
        else {
            panic!("no work");
        };
        assert_eq!(work.session_id, session);
        assert_eq!(work.arguments["text"], "secret");
        let answer = BrowserAnswer {
            result: json!({ "status": "ok" }),
            ..Default::default()
        };
        // Bob cannot answer for her.
        assert!(
            !personal_browser::finish(&db, ORG, bob, bobs, work.call_id, &answer)
                .await
                .unwrap()
        );
        assert!(
            personal_browser::finish(&db, ORG, ann, anns, work.call_id, &answer)
                .await
                .unwrap()
        );
    };
    let (answer, ()) = tokio::join!(browse(&cp, session, message, wait), machine);
    assert_eq!(answer.unwrap().result["status"], "ok");
    // The record stays without what was typed or shown.
    let kept: (String, Option<Value>, Option<Value>) = sqlx::query_as(
        "SELECT status, request, answer FROM personal_browser_calls WHERE browser_id = $1",
    )
    .bind(anns)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(kept, ("done".to_string(), None, None));

    // A second machine takes over, and the first is told.
    personal_browser::connect(&db, ORG, ann, "ann-laptop")
        .await
        .unwrap();
    assert!(matches!(
        personal_browser::next_within(&db, ORG, ann, anns, wait)
            .await
            .unwrap(),
        Next::Closed
    ));
    // It never picks this one up: the wait ends with a reason, and no payload.
    let error = browse(&cp, session, message, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(error.contains("did not answer"), "{error}");
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM personal_browser_calls WHERE request IS NOT NULL")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(left, 0);

    // Others in the conversation would see her pages.
    let joined = says(&cp, session, bob).await;
    for message in [message, joined] {
        let error = browse(&cp, session, message, wait).await.unwrap_err();
        assert!(error.contains("Several people"), "{error}");
    }
}

#[tokio::test]
async fn private_notes_in_a_channel_are_the_speakers_not_the_channel_owners() {
    use crate::domains::session_files::memory_mounts::{MemoryPerson, session_person};
    let (cp, _, _) = control_plane().await;
    let agent = assistant(&cp).await;
    let owner = cp.db.create_test_user(Uuid::now_v7()).await;
    // The agent owns what its channel opens, and is listed as a member of it.
    let (_, principal) =
        crate::domains::actors::lifecycle::ensure_identity_for_agent(&cp.db, ORG, &agent)
            .await
            .unwrap();
    let principal = principal.id;
    let channel = cp
        .db
        .create_agent_channel(
            ORG,
            crate::storage::CreateAgentChannelRow {
                agent_id: agent.id.uuid(),
                public_id: format!("appchan_{}", Uuid::now_v7().simple()),
                channel_type: "slack".into(),
                channel_config: json!({}),
                channel_config_encrypted: None,
                auth: None,
                auth_encrypted: None,
                enabled: true,
                status: "live".into(),
                actor_id: None,
                owner_principal_id: principal.uuid(),
                resolved_owner_user_id: Some(owner),
            },
        )
        .await
        .unwrap();
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.agent_id = Some(agent.id);
    row.channel_id = Some(channel.channel_id);
    row.owner_principal_id = principal;
    row.resolved_owner_user_id = Some(owner);
    let session = cp.db.create_session(row).await.unwrap();

    // Nobody has spoken: not even the owner's notes are there.
    let whose = || session_person(&cp.db, &session);
    assert_eq!(whose().await.unwrap(), None);
    let (ann, bob) = (
        slack_member(&cp, "Ann").await,
        slack_member(&cp, "Bob").await,
    );
    join(&cp, session.id, ann).await;
    assert_eq!(whose().await.unwrap(), Some(MemoryPerson::Actor(ann)));
    let notes = cp.db.ensure_actor_memory(ORG, ann).await.unwrap();
    let again = cp.db.ensure_actor_memory(ORG, ann).await.unwrap();
    assert_eq!(notes.id, again.id);
    // Someone else in the conversation: nobody's.
    join(&cp, session.id, bob).await;
    assert_eq!(whose().await.unwrap(), None);
}
