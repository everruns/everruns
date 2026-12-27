//! Triggers that run a saved script: the script must exist, only schedule,
//! webhook and GitHub triggers take one, and updates keep or clear it. A
//! `wake_if` question is stored beside it the same way.

use super::*;
use crate::domains::agent_scripts::commands::CreateAgentScript;
use crate::domains::agent_scripts::types::CreateAgentScriptRequest;
use everruns_contracts::runtime::saved_scripts::ScriptRun;

#[tokio::test]
async fn a_trigger_can_target_an_existing_saved_script() {
    let db = Arc::new(StorageBackend::test_database());
    let (agent_id, _) = seed_agent(&db).await;
    let ctx = role_ctx(db, OrgRole::Owner);
    let run = |script: &str| ScriptRun {
        script: script.to_string(),
        input: None,
        wake_agent_on_failure: false,
        wake_agent_on_output: false,
    };
    let with_script = |script: ScriptRun| CreateAgentTriggerRequest {
        name: None,
        script: Some(script),
        ..webhook_req(false)
    };

    let error = CreateAgentTrigger {
        agent_id: agent_id.clone(),
        req: with_script(run("triage")),
    }
    .run(&ctx)
    .await
    .expect_err("the script must exist");
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);

    CreateAgentScript {
        agent_id: agent_id.clone(),
        req: CreateAgentScriptRequest {
            name: "triage".to_string(),
            description: "Label new PRs.".to_string(),
            input_schema: None,
            body: "echo ok".to_string(),
        },
    }
    .run(&ctx)
    .await
    .expect("create script");

    let mut bad_input = run("triage");
    bad_input.input = Some(serde_json::json!([1]));
    let error = CreateAgentTrigger {
        agent_id: agent_id.clone(),
        req: with_script(bad_input),
    }
    .run(&ctx)
    .await
    .expect_err("input must be an object");
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);

    let error = CreateAgentTrigger {
        agent_id: agent_id.clone(),
        req: CreateAgentTriggerRequest {
            name: None,
            trigger_type: AgentTriggerType::McpEvent,
            ..with_script(run("triage"))
        },
    }
    .run(&ctx)
    .await
    .expect_err("MCP event triggers do not run scripts");
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);

    let trigger = CreateAgentTrigger {
        agent_id: agent_id.clone(),
        req: with_script(run("triage")),
    }
    .run(&ctx)
    .await
    .expect("a trigger can target an existing script");
    assert_eq!(
        trigger.config.get("script"),
        Some(&serde_json::to_value(run("triage")).unwrap())
    );

    // An update that leaves the script out keeps it; an empty name clears it.
    let kept = UpdateAgentTriggerCmd {
        agent_id: agent_id.clone(),
        trigger_id: trigger.id.to_string(),
        req: UpdateAgentTriggerRequest {
            message: Some("Run triage".to_string()),
            ..Default::default()
        },
    }
    .run(&ctx)
    .await
    .expect("update message");
    assert_eq!(
        kept.config.get("script"),
        Some(&serde_json::to_value(run("triage")).unwrap())
    );
    let cleared = UpdateAgentTriggerCmd {
        agent_id,
        trigger_id: trigger.id.to_string(),
        req: UpdateAgentTriggerRequest {
            script: Some(run("")),
            ..Default::default()
        },
    }
    .run(&ctx)
    .await
    .expect("clear script");
    assert_eq!(cleared.config.get("script"), None);
}

#[tokio::test]
async fn a_trigger_keeps_and_clears_its_wake_question() {
    let db = Arc::new(StorageBackend::test_database());
    let (agent_id, _) = seed_agent(&db).await;
    let ctx = role_ctx(db, OrgRole::Owner);
    let wake_if = |question: &str, threshold: f64| {
        Some(everruns_contracts::runtime::wake_check::WakeIf {
            question: question.to_string(),
            threshold,
        })
    };
    let create = |wake_if| CreateAgentTrigger {
        agent_id: agent_id.clone(),
        req: CreateAgentTriggerRequest {
            wake_if,
            ..webhook_req(false)
        },
    };
    let error = create(wake_if("Urgent?", 1.5))
        .run(&ctx)
        .await
        .expect_err("a threshold is a probability");
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);

    let trigger = create(wake_if(" Urgent? ", 0.7))
        .run(&ctx)
        .await
        .expect("a trigger can ask before it wakes the agent");
    let asked = serde_json::json!({"question": "Urgent?", "threshold": 0.7});
    assert_eq!(trigger.config.get("wake_if"), Some(&asked));

    let update = |req| UpdateAgentTriggerCmd {
        agent_id: agent_id.clone(),
        trigger_id: trigger.id.to_string(),
        req,
    };
    let kept = update(UpdateAgentTriggerRequest {
        message: Some("Look".to_string()),
        ..Default::default()
    })
    .run(&ctx)
    .await
    .expect("update message");
    assert_eq!(kept.config.get("wake_if"), Some(&asked));
    let cleared = update(UpdateAgentTriggerRequest {
        wake_if: wake_if("", 0.5),
        ..Default::default()
    })
    .run(&ctx)
    .await
    .expect("clear the question");
    assert_eq!(cleared.config.get("wake_if"), None);
}
