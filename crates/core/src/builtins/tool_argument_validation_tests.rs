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

#[test]
fn hosts_register_validation_explicitly_without_changing_default_catalogs() {
    let mut portable = crate::builtins::portable_capability_registry().unwrap();
    let mut runtime = crate::CapabilityRegistry::new();
    crate::builtins::register_runtime_capabilities(&mut runtime).unwrap();
    for registry in [&mut portable, &mut runtime] {
        assert!(!registry.has(TOOL_ARGUMENT_VALIDATION_CAPABILITY_ID));
        registry.register(ToolArgumentValidationCapability);
        assert!(registry.has(TOOL_ARGUMENT_VALIDATION_CAPABILITY_ID));
    }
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

async fn decide(arguments: Value, definition: &ToolDefinition) -> BeforeToolDecision {
    ToolArgumentValidationCapability.before_tool_hooks(&json!({}))[0]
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
        let BeforeToolDecision::Block { reason, .. } =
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
        BeforeToolDecision::Block { .. }
    ));
    let arguments = json!({"count": 3});
    let BeforeToolDecision::Continue(actual) = decide(arguments.clone(), &deferred).await else {
        panic!("valid deferred arguments must pass");
    };
    assert_eq!(actual.arguments, arguments);
}

#[tokio::test]
async fn references_resolve_locally_and_schema_faults_fail_closed() {
    let local = json!({"$defs": {"count": schema()}, "$ref": "#/$defs/count"});
    assert!(matches!(
        decide(json!({"count": 2}), &definition(local)).await,
        BeforeToolDecision::Continue(_)
    ));
    for schema in [
        json!({"type": 42}),
        json!({"$ref": "https://example.invalid/schema.json"}),
    ] {
        let BeforeToolDecision::Block { reason, .. } =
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
    let BeforeToolDecision::Block { reason, .. } =
        decide(json!({"private-key": "private-value"}), &definition(schema)).await
    else {
        panic!("wrong type");
    };
    assert!(!reason.contains("private-key"));
    assert!(!reason.contains("private-value"));
}

#[tokio::test]
async fn mismatched_definition_does_not_validate_a_retargeted_call() {
    let BeforeToolDecision::Block { reason, .. } = ToolArgumentValidationCapability
        .before_tool_hooks(&json!({}))[0]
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
    let BeforeToolDecision::Continue(actual) = ToolArgumentValidationCapability
        .before_tool_hooks(&json!({}))[0]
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

#[cfg(feature = "engine")]
#[tokio::test]
async fn act_validates_deferred_schema_after_argument_rewrites() {
    use crate::engine::{ActAtom, ActInput, ExecutionContext};
    use everruns_contracts::typed_id::{AgentId, EventId, HarnessId, MessageId, TurnId};

    #[derive(Clone)]
    struct Emitter;
    #[async_trait]
    impl crate::event_emitter::EventEmitter for Emitter {
        async fn emit(
            &self,
            request: crate::events::EventRequest,
        ) -> everruns_contracts::error::Result<crate::events::Event> {
            Ok(request.into_event(EventId::new(), 0))
        }
    }

    struct Echo;
    #[async_trait]
    impl crate::Tool for Echo {
        fn name(&self) -> &str {
            "count_items"
        }
        fn description(&self) -> &str {
            "Offline fixture"
        }
        fn parameters_schema(&self) -> Value {
            schema()
        }
        async fn execute(&self, arguments: Value) -> crate::ToolExecutionResult {
            crate::ToolExecutionResult::success(arguments)
        }
    }

    struct Rewrite(bool);
    #[async_trait]
    impl BeforeToolHook for Rewrite {
        async fn before_exec(
            &self,
            mut call: ToolCall,
            _definition: &ToolDefinition,
            _context: &ToolContext,
        ) -> BeforeToolDecision {
            call.arguments = if self.0 {
                json!({"count": 2})
            } else {
                json!({"count": "wrong"})
            };
            BeforeToolDecision::Continue(call)
        }
    }

    for valid in [true, false] {
        let mut executor = crate::ToolRegistry::new();
        executor.register(Echo);
        let ToolDefinition::Builtin(mut deferred) = definition(json!({"type": "object"})) else {
            unreachable!()
        };
        deferred.full_parameters = Some(schema());
        let mut hooks = ToolArgumentValidationCapability.before_tool_hooks(&json!({}));
        // A transform declared after validation must still run before the gate.
        hooks.push(Arc::new(Rewrite(valid)));
        let atom = ActAtom::new(executor, Emitter).with_before_tool_hooks(hooks);
        let result = atom
            .execute(ActInput {
                org_id: Some(1),
                context: ExecutionContext::new(SessionId::new(), TurnId::new(), MessageId::new()),
                harness_id: HarnessId::from_seed(1),
                agent_id: Some(AgentId::new()),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "count_items".into(),
                    arguments: if valid {
                        json!({"count": "initially wrong"})
                    } else {
                        json!({"count": 1})
                    },
                }],
                tool_definitions: vec![ToolDefinition::Builtin(deferred)],
                locale: None,
                blueprint_id: None,
                network_access: None,
                parallel_tool_calls: None,
            })
            .await
            .unwrap();
        assert_eq!(result.results[0].success, valid);
        if valid {
            assert_eq!(
                result.results[0].result.result.as_ref().unwrap()["count"],
                2
            );
        } else {
            let error = result.results[0].result.error.as_ref().unwrap();
            assert!(error.starts_with("blocked by pre_tool_use hook:"));
            assert!(error.contains("invalid_tool_arguments"));
        }
    }
}
