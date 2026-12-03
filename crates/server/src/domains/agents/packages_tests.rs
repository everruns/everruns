use super::scrub_channel;
use serde_json::json;

#[test]
fn scrub_channel_drops_install_and_traffic_state() {
    let mut config = json!({
        "channel_id": "C0CLYHKSR38",
        "session_mode": "per_channel",
        "slack_app_provisioned": true,
        "first_message_received_at": "2026-12-02T00:00:00Z",
    });
    scrub_channel(&mut config);
    assert_eq!(config, json!({"session_mode": "per_channel"}));
}
