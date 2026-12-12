//! CLI spelling must preserve the same policy and scope as nested tools.
use super::*;
use everruns_contracts::runtime::tool_hooks::NestedToolPolicy;
use everruns_contracts::tool_types::{ToolCall, ToolDefinition, ToolResult};
#[derive(Default)]
pub(super) struct Policy {
    pub(super) deny: bool,
    pub(super) rewrite: bool,
    pub(super) approve: bool,
    pub(super) after: std::sync::Mutex<usize>,
}
#[async_trait]
impl NestedToolPolicy for Policy {
    async fn authorize(
        &self,
        mut call: ToolCall,
        _: &ToolDefinition,
        _: &ToolContext,
    ) -> Result<ToolCall, ToolResult> {
        if self.deny || self.approve {
            return Err(ToolResult {
                tool_call_id: call.id.clone(),
                details: None,
                images: None,
                connection_required: None,
                raw_output: None,
                error: self.deny.then(|| "blocked by CLI policy".into()),
                result: self.approve.then(|| {
                    json!({"code":everruns_contracts::TOOL_APPROVAL_REQUIRED_CODE,
                    "tool_call_id":call.id,"tool":call.name,"arguments":call.arguments})
                }),
            });
        }
        if self.rewrite {
            call.arguments = json!({"commands":"everruns agents list --limit 1"});
        }
        Ok(call)
    }
    async fn after_exec(
        &self,
        _: &ToolCall,
        _: &ToolDefinition,
        result: &mut ToolResult,
        _: &ToolContext,
    ) {
        *self.after.lock().unwrap() += 1;
        if self.rewrite {
            result.result = Some(json!("post-processed CLI output"));
        }
    }
}
#[tokio::test]
async fn forwarded_cli_applies_rewritten_arguments_and_post_hook() {
    let (mut context, received) = context_with_spelled_tool(None);
    let policy = Arc::new(Policy {
        rewrite: true,
        ..Default::default()
    });
    context.nested_tool_policy = Some(policy.clone());
    let result = BashTool::default()
        .execute_with_context(json!({"commands":"everruns agents list"}), &context)
        .await;
    let ToolExecutionResult::Success(output) = result else {
        panic!("{result:?}")
    };
    assert_eq!(
        received.lock().unwrap().as_slice(),
        ["everruns agents list --limit 1"]
    );
    assert_eq!(*policy.after.lock().unwrap(), 1);
    assert_eq!(output["stdout"], "post-processed CLI output\n");
}
#[tokio::test]
async fn denied_or_missing_cli_policy_never_dispatches() {
    for missing in [false, true] {
        let (mut context, received) = context_with_spelled_tool(None);
        context.nested_tool_policy = (!missing).then(|| {
            Arc::new(Policy {
                deny: true,
                ..Default::default()
            }) as Arc<dyn NestedToolPolicy>
        });
        let _ = BashTool::default()
            .execute_with_context(json!({"commands":"everruns agents list"}), &context)
            .await;
        assert!(received.lock().unwrap().is_empty());
    }
}
#[tokio::test]
async fn approval_stops_following_cli_calls() {
    let (mut context, received) = context_with_spelled_tool(None);
    context.nested_tool_policy = Some(Arc::new(Policy {
        approve: true,
        ..Default::default()
    }));
    let result = BashTool::default()
        .execute_with_context(
            json!({"commands":"everruns agents list; everruns agents delete --id x"}),
            &context,
        )
        .await;
    assert!(received.lock().unwrap().is_empty());
    let ToolExecutionResult::Success(output) = result else {
        panic!("expected a structured approval result, got {result:?}")
    };
    assert_eq!(
        output["code"],
        everruns_contracts::TOOL_APPROVAL_REQUIRED_CODE,
        "{output:#?}"
    );
    assert_eq!(
        output["tools"]["stopped"]["reason"], "needs_approval",
        "{output:#?}"
    );
}
#[tokio::test]
async fn model_tool_cannot_inherit_bash_scope_but_declared_cli_can() {
    for declared in [false, true] {
        let (mut context, received) = context_with_spelled_tool(None);
        context.visible_tool_names = Some(Arc::new(["bash".to_owned()].into_iter().collect()));
        if declared {
            let tool = context
                .tool_registry
                .as_ref()
                .unwrap()
                .get("execute")
                .unwrap()
                .clone();
            context.tool_registry = None;
            context = context.with_extension(Arc::new(
                everruns_contracts::runtime::tools::RuntimeCliTools(vec![tool]),
            ));
        }
        let _ = BashTool::default()
            .execute_with_context(json!({"commands":"everruns agents list"}), &context)
            .await;
        assert_eq!(received.lock().unwrap().len(), usize::from(declared));
    }
}
