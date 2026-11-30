//! Slack uses the shared proxy-aware, bounded WebSocket upgrade.
pub(super) async fn connect(
    url: &str,
) -> Result<tokio_tungstenite::WebSocketStream<reqwest::Upgraded>, super::socket_mode::SocketError>
{
    crate::channels::socket_transport::connect(url)
        .await
        .map_err(|error| super::socket_mode::SocketError::Transport(error.to_string()))
}
