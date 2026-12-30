use super::*;
use everruns_contracts::permissions::PermissionMode;
use everruns_contracts::runtime::personal_browser::BrowserImage;
use everruns_contracts::typed_id::SessionId;
use serde_json::json;

struct Host(
    Result<BrowserAnswer, String>,
    std::sync::Mutex<Vec<PersonalBrowserCall>>,
);

#[async_trait]
impl PersonalBrowserHost for Host {
    async fn call(&self, call: PersonalBrowserCall) -> Result<BrowserAnswer, String> {
        self.1.lock().unwrap().push(call);
        self.0.clone()
    }
}

async fn run(
    answer: Result<BrowserAnswer, String>,
    arguments: Value,
) -> (ToolExecutionResult, Vec<PersonalBrowserCall>) {
    let host = Arc::new(Host(answer, Default::default()));
    let mut context = ToolContext::new(SessionId::new());
    context
        .extensions
        .insert(Arc::new(PersonalBrowserExt(host.clone())));
    let tool = PersonalBrowserCapability
        .tools_with_config(&json!({"max_actions_per_session": 7}))
        .remove(0);
    let result = tool.execute_with_context(arguments, &context).await;
    let calls = host.1.lock().unwrap().clone();
    (result, calls)
}

#[tokio::test]
async fn an_action_goes_out_with_the_settings_and_comes_back_with_its_image() {
    let answer = BrowserAnswer {
        result: json!({"status": "ok"}),
        images: vec![BrowserImage {
            base64: "aGk=".into(),
            media_type: "image/png".into(),
        }],
        error: None,
    };
    let (result, calls) = run(Ok(answer), json!({"action": "screenshot"})).await;
    let ToolExecutionResult::SuccessWithImages { result, images } = result else {
        panic!("{result:?}");
    };
    assert_eq!(result["status"], "ok");
    assert_eq!(images[0].media_type, "image/png");
    assert_eq!(calls[0].arguments, json!({"action": "screenshot"}));
    assert_eq!(calls[0].config["max_actions_per_session"], 7);
}

#[tokio::test]
async fn failures_and_refusals_reach_the_model_and_bad_calls_never_leave() {
    let failed = BrowserAnswer {
        error: Some("no such tab".into()),
        ..Default::default()
    };
    let (result, _) = run(Ok(failed), json!({"action": "list_tabs"})).await;
    assert!(matches!(result, ToolExecutionResult::ToolError(text) if text == "no such tab"));
    let (result, _) = run(Err("not connected".into()), json!({"action": "list_tabs"})).await;
    assert!(matches!(result, ToolExecutionResult::ToolError(text) if text == "not connected"));
    let (result, calls) = run(Err("x".into()), json!({"action": "javascript_exec"})).await;
    assert!(matches!(result, ToolExecutionResult::ToolError(_)));
    assert!(calls.is_empty());
}

#[test]
fn only_the_person_can_allow_it_and_it_asks_first() {
    let hints = PersonalBrowserCapability.tools().remove(0).hints();
    let permission = hints.permission.expect("a permission");
    assert_eq!(permission.name, "personal.browser.use");
    assert_eq!(permission.acts_as, PermissionAccount::Person);
    assert_eq!(permission.default, PermissionMode::Ask);
}
