//! What an agent asks a person for, through the `everruns` facade alone.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use everruns::permissions::{
    Answer, Approver, PendingPermission, PermissionRequest, PermissionScope, Permissions,
    ToolPermission, async_trait,
};
use everruns::{
    Agent, FunctionTool, InMemoryEngine, LlmSimConfig, Model, Session, SessionId, ToolCall,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// Refunds each of `orders` in turn, retrying is up to the script.
fn agent(orders: &[&str], runs: &Arc<AtomicUsize>) -> everruns::AgentBuilder {
    let mut calls: Vec<Vec<ToolCall>> = orders
        .iter()
        .enumerate()
        .map(|(n, order)| {
            vec![ToolCall {
                id: format!("call_{n}"),
                name: "refund".into(),
                arguments: json!({"order": order}),
            }]
        })
        .collect();
    calls.push(vec![]);
    let runs = runs.clone();
    let refund = FunctionTool::new(
        "refund",
        "Refund an order.",
        json!({"type": "object", "properties": {"order": {"type": "string"}}}),
        move |_: Value| {
            let runs = runs.clone();
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(json!({"refunded": true}))
            }
        },
    )
    .permission(
        ToolPermission::new("orders.refund")
            .title("Refund orders")
            .target("order", "{order}"),
    );
    Agent::builder()
        .instructions("Help customers.")
        .model(Model::simulated_with_config(
            LlmSimConfig::fixed("Done.").with_tool_call_sequence(calls),
        ))
        .tool(refund)
}

struct Desk(Answer, Arc<AtomicUsize>);

#[async_trait]
impl Approver for Desk {
    async fn ask(&self, _: SessionId, request: &PermissionRequest, _: &ToolCall) -> Answer {
        assert_eq!(request.permission, "orders.refund");
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.clone()
    }
}

#[tokio::test]
async fn an_approver_answers_while_the_turn_waits() {
    for (answer, asked_times, ran) in [
        (Answer::allow(PermissionScope::Chat), 1, 2),
        (Answer::allow(PermissionScope::Once), 2, 2),
        (Answer::deny_with("ask finance"), 2, 0),
    ] {
        let (runs, asked) = (Arc::default(), Arc::new(AtomicUsize::new(0)));
        let agent = agent(&["A1", "A1"], &runs)
            .permission_approver(Desk(answer.clone(), asked.clone()))
            .build()
            .unwrap();
        let session = InMemoryEngine::new().create(agent);
        session.send("refund").await.unwrap().wait().await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), ran, "{answer:?}");
        assert_eq!(asked.load(Ordering::SeqCst), asked_times, "{answer:?}");
    }
}

#[tokio::test]
async fn settings_allow_and_refuse_without_asking() {
    for (settings, ran) in [
        (Permissions::new().allow("orders.refund"), 1),
        (Permissions::new().never("orders.*"), 0),
    ] {
        let runs = Arc::default();
        let agent = agent(&["A1"], &runs).permissions(settings).build().unwrap();
        let session = InMemoryEngine::new().create(agent);
        session.send("refund").await.unwrap().wait().await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), ran);
        assert!(session.permission_requests().await.unwrap().is_empty());
    }
}

async fn waiting(session: &Session) -> PendingPermission {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(request) = session.permission_requests().await.unwrap().pop() {
                return request;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turn asks")
}

#[tokio::test]
async fn a_paused_turn_is_answered_later_and_the_grant_taken_back() {
    let runs = Arc::default();
    // Asked, retried after the yes, run on the grant, then asked again.
    let agent = agent(&["A1", "A1", "A1", "A2"], &runs).build().unwrap();
    let session = InMemoryEngine::new().create(agent);
    let turn = session.send("refund").await.unwrap();
    let request = waiting(&session).await;
    assert_eq!(request.tool, "refund");
    assert_eq!(request.request.target.as_ref().unwrap().id, "A1");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    // A session keeps nothing beyond itself without a store.
    let too_long = Answer::allow(PermissionScope::Always);
    assert!(
        session
            .answer_permission(Uuid::new_v4(), &request, too_long)
            .await
            .is_err()
    );
    session
        .answer_permission(
            Uuid::new_v4(),
            &request,
            Answer::allow(PermissionScope::Chat),
        )
        .await
        .unwrap();
    let request = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let request = waiting(&session).await;
            if request.request.target.as_ref().unwrap().id == "A2" {
                return request;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    session
        .answer_permission(Uuid::new_v4(), &request, Answer::deny())
        .await
        .unwrap();
    turn.wait().await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 2);

    let grants = session.grants().await.unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].permission, "orders.refund");
    assert!(
        session
            .revoke_grant(Uuid::new_v4(), &grants[0].id)
            .await
            .unwrap()
    );
    assert!(session.grants().await.unwrap().is_empty());
    assert!(
        !session
            .revoke_grant(Uuid::new_v4(), &grants[0].id)
            .await
            .unwrap()
    );
}
