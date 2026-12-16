use super::*;
use everruns_contracts::{BuiltinTool, typed_id::SessionId};

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"count": {"type": "integer", "minimum": 1}},
        "required": ["count"],
        "additionalProperties": false
    })
}

fn definition(schema: Value) -> ToolDefinition {
    ToolDefinition::Builtin(BuiltinTool {
        name: "count_items".into(),
        display_name: None,
        description: String::new(),
        parameters: schema,
        policy: Default::default(),
        category: None,
        deferrable: Default::default(),
        hints: Default::default(),
        full_parameters: None,
    })
}

async fn decide(arguments: Value, definition: &ToolDefinition) -> PreToolUseDecision {
    ToolArgumentValidationCapability.pre_tool_use_hooks()[0]
        .before_exec(
            ToolCall {
                id: "call_1".into(),
                name: "count_items".into(),
                arguments,
            },
            definition,
            &ToolContext::new(SessionId::new()),
        )
        .await
}

#[tokio::test]
async fn invalid_arguments_are_blocked_without_echoing_values_or_unknown_keys() {
    for arguments in [
        json!({}),
        json!({"count": "private-value"}),
        json!({"count": 0}),
        json!({"count": 1, "private-key": "private-value"}),
        json!("{malformed-json"),
    ] {
        let PreToolUseDecision::Block { reason, .. } =
            decide(arguments, &definition(schema())).await
        else {
            panic!("invalid arguments must not reach the executor");
        };
        let diagnostic: Value = serde_json::from_str(&reason).unwrap();
        assert_eq!(diagnostic["error"], "invalid_tool_arguments");
        assert_eq!(diagnostic["retryable"], true);
        for value in ["private-value", "private-key", "malformed-json"] {
            assert!(!reason.contains(value));
        }
        assert!(reason.len() < 4096);
    }
}

#[tokio::test]
async fn deferred_definition_uses_authoritative_full_schema() {
    let ToolDefinition::Builtin(mut deferred) = definition(json!({"type": "object"})) else {
        unreachable!()
    };
    deferred.full_parameters = Some(schema());
    let deferred = ToolDefinition::Builtin(deferred);
    assert!(matches!(
        decide(json!({"count": "private-value"}), &deferred).await,
        PreToolUseDecision::Block { .. }
    ));
    let arguments = json!({"count": 3});
    let PreToolUseDecision::Continue(actual) = decide(arguments.clone(), &deferred).await else {
        panic!("valid deferred arguments must pass");
    };
    assert_eq!(actual.arguments, arguments);
}

#[tokio::test]
async fn references_resolve_locally_and_schema_faults_fail_closed() {
    let local = json!({"$defs": {"count": schema()}, "$ref": "#/$defs/count"});
    assert!(matches!(
        decide(json!({"count": 2}), &definition(local)).await,
        PreToolUseDecision::Continue(_)
    ));
    for schema in [
        json!({"type": 42}),
        json!({"$ref": "https://example.invalid/schema.json"}),
    ] {
        let PreToolUseDecision::Block { reason, .. } =
            decide(json!({"count": "private-value"}), &definition(schema)).await
        else {
            panic!("unusable schema must not silently disable validation");
        };
        let diagnostic: Value = serde_json::from_str(&reason).unwrap();
        assert_eq!(diagnostic["error"], "invalid_tool_schema");
        assert_eq!(diagnostic["retryable"], false);
        assert!(!reason.contains("private-value"));
        assert!(!reason.contains("example.invalid"));
    }
}

#[tokio::test]
async fn diagnostic_uses_schema_path_for_dynamic_property_names() {
    let schema = json!({"type": "object", "additionalProperties": {"type": "integer"}});
    let PreToolUseDecision::Block { reason, .. } =
        decide(json!({"private-key": "private-value"}), &definition(schema)).await
    else {
        panic!("wrong type");
    };
    assert!(!reason.contains("private-key"));
    assert!(!reason.contains("private-value"));
}

#[tokio::test]
async fn mismatched_definition_does_not_validate_a_retargeted_call() {
    let PreToolUseDecision::Block { reason, .. } = ToolArgumentValidationCapability
        .pre_tool_use_hooks()[0]
        .before_exec(
            ToolCall {
                id: "call_1".into(),
                name: "different_tool".into(),
                arguments: json!({"count": 1}),
            },
            &definition(schema()),
            &ToolContext::new(SessionId::new()),
        )
        .await
    else {
        panic!("a different tool needs its own authoritative schema")
    };
    assert!(reason.contains("invalid_tool_schema"));
}

#[tokio::test]
async fn registry_argument_upgrades_and_reserved_narration_remain_compatible() {
    struct LegacyCount;
    #[async_trait]
    impl crate::Tool for LegacyCount {
        fn name(&self) -> &str {
            "count_items"
        }
        fn description(&self) -> &str {
            "Offline fixture"
        }
        fn parameters_schema(&self) -> Value {
            schema()
        }
        fn upgrade_arguments(&self, mut arguments: Value) -> Value {
            let object = arguments.as_object_mut().unwrap();
            if let Some(count) = object.remove("n") {
                object.insert("count".into(), count);
            }
            arguments
        }
        async fn execute(&self, _arguments: Value) -> crate::ToolExecutionResult {
            unreachable!("hook only")
        }
    }
    let mut registry = crate::ToolRegistry::new();
    registry.register(LegacyCount);
    let original = ToolCall {
        id: "call_1".into(),
        name: "count_items".into(),
        arguments: json!({"n": 2, "human_intent": "Counting"}),
    };
    let PreToolUseDecision::Continue(actual) = ToolArgumentValidationCapability
        .pre_tool_use_hooks()[0]
        .before_exec(
            original.clone(),
            &definition(schema()),
            &ToolContext::new(SessionId::new()).with_tool_registry(Arc::new(registry)),
        )
        .await
    else {
        panic!("the registry accepts this execution view")
    };
    assert_eq!(
        actual, original,
        "validation must not alter approval's call"
    );
}

#[test]
fn cache_is_bounded_and_keyed_by_schema_not_tool_name() {
    let hook = ToolArgumentValidationHook::default();
    let original = hook.validator(&schema()).unwrap();
    assert!(Arc::ptr_eq(&original, &hook.validator(&schema()).unwrap()));
    for minimum in 0..VALIDATOR_CACHE_LIMIT + 2 {
        let validator = hook
            .validator(&json!({"type": "integer", "minimum": minimum}))
            .unwrap();
        assert!(!validator.is_valid(&json!(-1)));
    }
    assert_eq!(hook.validators.lock().unwrap().len(), VALIDATOR_CACHE_LIMIT);
}
