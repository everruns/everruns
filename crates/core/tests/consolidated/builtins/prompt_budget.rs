#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Prompt-size ratchets for portable policy capabilities.

use everruns_contracts::typed_id::SessionId;
use everruns_core::builtins::{
    AskUserCapability, BudgetingCapability, MessageMetadataCapability, SelfBudgetCapability,
    SoftApprovalCapability, StatelessTodoListCapability,
};
use everruns_core::{Capability, SystemPromptContext};

async fn assert_contribution_under(cap: &dyn Capability, max_bytes: usize) {
    let ctx = SystemPromptContext::without_file_store(SessionId::new());
    let prompt = cap
        .system_prompt_contribution(&ctx, &serde_json::Value::Null)
        .await
        .unwrap_or_else(|| panic!("{} did not contribute a prompt", cap.id()));
    assert!(
        !prompt.trim().is_empty(),
        "{} contributed an empty prompt",
        cap.id()
    );
    assert!(
        prompt.len() <= max_bytes,
        "{}: contribution is {} bytes (~{} tokens), cap is {} bytes",
        cap.id(),
        prompt.len(),
        prompt.len() / 4,
        max_bytes,
    );
}

#[tokio::test]
async fn stateless_todo_list_prompt_within_budget() {
    assert_contribution_under(&StatelessTodoListCapability, 450).await;
}

#[tokio::test]
async fn message_metadata_prompt_within_budget() {
    assert_contribution_under(&MessageMetadataCapability, 350).await;
}

#[tokio::test]
async fn budgeting_prompt_within_budget() {
    assert_contribution_under(&BudgetingCapability, 300).await;
}

#[tokio::test]
async fn self_budget_prompt_within_budget() {
    assert_contribution_under(&SelfBudgetCapability, 475).await;
}

/// Paid on every turn of every session that enables it, including the two
/// default harnesses, so the block stays one screen of guidance.
#[tokio::test]
async fn soft_approval_prompt_within_budget() {
    assert_contribution_under(&SoftApprovalCapability::new(), 1750).await;
}

/// Raised for the `secret` and `text` question kinds. Their guidance is
/// enforced rather than advisory: it directs open answers through the
/// structured path and credentials through the safe collection path.
#[tokio::test]
async fn ask_user_prompt_within_budget() {
    assert_contribution_under(&AskUserCapability::client_side(), 850).await;
}
