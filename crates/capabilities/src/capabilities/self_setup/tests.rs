use super::*;
use everruns_contracts::permissions::{PermissionMode, PermissionScope};
use everruns_contracts::typed_id::SessionId;
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::ToolExecutionResult;

#[derive(Default)]
struct Host(std::sync::Mutex<Vec<(Operation, Value)>>);

#[async_trait]
impl SelfSetupHost for Host {
    async fn call(&self, operation: Operation, arguments: Value) -> Result<Value, String> {
        self.0.lock().unwrap().push((operation, arguments));
        Ok(json!({ "ok": true }))
    }
}

fn names(config: Value) -> Vec<String> {
    SelfSetupCapability
        .tools_with_config(&config)
        .iter()
        .map(|tool| tool.name().to_string())
        .collect()
}

fn tool(config: Value, name: &str) -> Box<dyn Tool> {
    SelfSetupCapability
        .tools_with_config(&config)
        .into_iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

async fn run(tool: &dyn Tool, host: Arc<Host>, arguments: Value) -> ToolExecutionResult {
    let mut context = ToolContext::new(SessionId::new());
    context.extensions.insert(Arc::new(SelfSetupExt(host)));
    tool.execute_with_context(arguments, &context).await
}

#[test]
fn the_owner_chooses_which_tools_exist() {
    let default = names(json!({}));
    assert!(default.contains(&"save_my_schedule".to_string()));
    assert!(default.contains(&"edit_my_instructions".to_string()));
    assert!(!default.contains(&"set_my_capability".to_string()));
    assert!(default.contains(&"save_my_skill".to_string()));
    assert!(!default.contains(&"set_my_plugin".to_string()));
    assert!(!default.contains(&"save_my_script".to_string()));
    assert!(names(json!({"scripts": true})).contains(&"save_my_script".to_string()));
    assert!(!default.contains(&"set_my_repository".to_string()));
    assert!(names(json!({"repositories": true})).contains(&"set_my_repository".to_string()));
    let plugins = names(json!({"skills": false, "plugins": true}));
    assert!(!plugins.contains(&"save_my_skill".to_string()));
    // A plugin's skills are read the same way.
    for name in ["read_my_skill", "find_my_plugins", "set_my_plugin"] {
        assert!(plugins.contains(&name.to_string()), "{name}");
    }
    let narrowed = names(json!({"instructions": false, "capabilities": ["web_search"]}));
    assert!(!narrowed.contains(&"edit_my_instructions".to_string()));
    assert!(narrowed.contains(&"set_my_capability".to_string()));
}

#[test]
fn capabilities_that_decide_what_it_may_do_are_never_on_the_list() {
    for id in PROTECTED_CAPABILITIES {
        let config = json!({ "capabilities": [id] });
        assert!(
            SelfSetupCapability.validate_config(&config).is_err(),
            "{id}"
        );
        // A config saved some other way still gives nothing.
        assert!(
            SelfSetupLimits::from_config(&config)
                .capabilities
                .is_empty()
        );
    }
    assert!(
        SelfSetupCapability
            .validate_config(&json!({"capabilities": ["web_search"]}))
            .is_ok()
    );
    assert!(
        SelfSetupCapability
            .validate_config(&json!({"other": 1}))
            .is_err()
    );
}

#[test]
fn adding_asks_and_taking_away_does_not() {
    let config = json!({"capabilities": ["web_search"], "plugins": true, "scripts": true, "repositories": true});
    let resolved = |name: &str, arguments: Value| {
        tool(config.clone(), name)
            .hints()
            .permission
            .unwrap_or_else(|| panic!("{name} declares no permission"))
            .for_call(&arguments)
            .clone()
    };
    assert_eq!(
        resolved("save_my_schedule", json!({"name": "brief"})).default,
        PermissionMode::Ask
    );
    let edit = resolved("edit_my_instructions", json!({"text": "x"}));
    assert_eq!(edit.longest, PermissionScope::Once);
    let on = resolved(
        "set_my_capability",
        json!({"capability": "web_search", "enabled": true}),
    );
    assert_eq!(on.default, PermissionMode::Ask);
    let skill = resolved("save_my_skill", json!({"name": "a"}));
    assert_eq!(skill.default, PermissionMode::Ask);
    assert_eq!(skill.longest, PermissionScope::Once);
    let script = resolved("save_my_script", json!({"name": "a"}));
    assert_eq!(script.default, PermissionMode::Ask);
    assert_eq!(script.longest, PermissionScope::Once);
    let plugin = resolved("set_my_plugin", json!({"plugin": "a", "enabled": true}));
    assert_eq!(plugin.default, PermissionMode::Ask);
    // Leave to read a repository is not leave to push to it.
    let read = resolved(
        "set_my_repository",
        json!({"repo": "a/b", "access": "read"}),
    );
    let write = resolved(
        "set_my_repository",
        json!({"repo": "a/b", "access": "write"}),
    );
    assert_eq!(read.default, PermissionMode::Ask);
    assert_eq!(write.default, PermissionMode::Ask);
    assert_ne!(read.name, write.name);
    for (name, arguments) in [
        (
            "set_my_repository",
            json!({"repo": "a/b", "access": "none"}),
        ),
        ("delete_my_skill", json!({"name": "a"})),
        ("delete_my_script", json!({"name": "a"})),
        ("set_my_plugin", json!({"plugin": "a", "enabled": false})),
        ("delete_my_schedule", json!({"name": "a"})),
        (
            "set_my_capability",
            json!({"capability": "web_search", "enabled": false}),
        ),
    ] {
        assert_eq!(
            resolved(name, arguments).default,
            PermissionMode::Allow,
            "{name}"
        );
    }
}

/// A yes from one person must never let the agent do it for another.
#[test]
fn only_the_person_can_answer() {
    let config = json!({"capabilities": ["web_search"], "plugins": true, "repositories": true});
    for name in names(config.clone()) {
        let Some(permission) = tool(config.clone(), &name).hints().permission else {
            assert!(!Operation::parse(&name).unwrap().changes(), "{name}");
            continue;
        };
        for enabled in [true, false] {
            let asked = permission.for_call(&json!({ "enabled": enabled }));
            assert_eq!(
                asked.acts_as,
                everruns_contracts::permissions::PermissionAccount::Person,
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn the_limits_hold_whatever_the_model_sends() {
    let host = Arc::new(Host::default());
    let set = tool(json!({"capabilities": ["web_search"]}), "set_my_capability");
    let refused = run(
        set.as_ref(),
        host.clone(),
        json!({"capability": "platform", "enabled": true}),
    )
    .await;
    assert!(matches!(refused, ToolExecutionResult::ToolError(_)));
    assert!(
        host.0.lock().unwrap().is_empty(),
        "nothing reached the host"
    );

    let done = run(
        set.as_ref(),
        host.clone(),
        json!({"capability": "web_search", "enabled": true}),
    )
    .await;
    assert!(matches!(done, ToolExecutionResult::Success(_)));
    assert_eq!(host.0.lock().unwrap()[0].0, Operation::SetCapability);
}

#[tokio::test]
async fn a_host_without_a_control_plane_says_so() {
    let context = ToolContext::new(SessionId::new());
    let answer = tool(json!({}), "get_my_setup")
        .execute_with_context(json!({}), &context)
        .await;
    assert!(matches!(answer, ToolExecutionResult::ToolError(_)));
}

#[test]
fn every_operation_is_found_by_its_tool_name() {
    for operation in Operation::ALL {
        assert_eq!(Operation::parse(operation.as_str()), Some(operation));
    }
    assert_eq!(Operation::parse("update_agent"), None);
}
