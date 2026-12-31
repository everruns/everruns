//! Sign-in prompts: a tool call that stopped for want of a sign-in, shown on
//! a platform that can draw one (`ChannelDeliveryAdapter::connections`).

use everruns_contracts::error_causes::WithCauses as _;
use serde_json::Value;
use tracing::warn;

use super::TurnDelivery;
use crate::channel_runtime::DeliveryResult;

impl TurnDelivery {
    pub(super) async fn prompt_connection(&mut self, data: &Value) {
        let Some(surface) = self.adapter.connections() else {
            return;
        };
        let Some(prompt) = crate::channel_runtime::connection_prompt(data) else {
            return;
        };
        // One prompt per sign-in and turn: a model that retries the tool must
        // not stack identical buttons in the thread, and one call can report
        // it twice (its result, then its request).
        let key = format!("connection:{}", prompt.provider);
        if self.effects_done.contains(&key) || self.before_write(&key, false).await.is_err() {
            return;
        }
        let result = surface
            .prompt(self.session_id, &prompt, &self.context)
            .await;
        self.after_write(&result).await;
        match result {
            DeliveryResult::Ok => {
                self.effects_done.insert(key);
            }
            error => {
                warn!(session_id = %self.session_id, error = %error.with_causes(), "channel: could not show a sign-in prompt");
            }
        }
    }
}
