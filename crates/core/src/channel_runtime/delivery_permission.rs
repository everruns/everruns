//! Permission cards: what a paused turn waits for a person to allow, shown on
//! a platform that can draw it (`ChannelApprovalPrompt::permission`).

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::channel::PermissionPrompt;
use everruns_contracts::tool_types::ToolApprovalRequired;
use serde_json::Value;
use tracing::warn;

use super::TurnDelivery;
use crate::channel_runtime::DeliveryResult;

/// The permission requests in a `tool.call_requested` event's data. Only
/// calls the engine wrote count.
fn permission_prompts(data: &Value) -> Vec<PermissionPrompt> {
    let calls = data.get("tool_calls").and_then(Value::as_array);
    calls
        .into_iter()
        .flatten()
        .filter_map(|call| {
            let id = call.get("id")?.as_str()?;
            let name = call.get("name")?.as_str()?;
            let held = ToolApprovalRequired::from_request_call(id, name, call.get("arguments")?)?;
            Some(PermissionPrompt {
                request_id: id.to_string(),
                tool: held.tool,
                request: *held.permission?,
            })
        })
        .collect()
}

impl TurnDelivery {
    pub(super) async fn prompt_permissions(&mut self, data: &Value) {
        if self.adapter.approvals().is_none() {
            return;
        }
        for prompt in permission_prompts(data) {
            let key = format!("permission:{}", prompt.request_id);
            if self.effects_done.contains(&key) || self.before_write(&key, false).await.is_err() {
                continue;
            }
            let Some(approvals) = self.adapter.approvals() else {
                return;
            };
            let result = approvals
                .permission(self.session_id, &prompt, &self.context)
                .await;
            self.after_write(&result).await;
            match result {
                DeliveryResult::Ok => {
                    self.effects_done.insert(key);
                }
                error => {
                    warn!(session_id = %self.session_id, error = %error.with_causes(), "channel: could not show a permission request");
                }
            }
        }
    }
}
