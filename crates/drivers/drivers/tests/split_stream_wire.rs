#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
// Real provider streams, served over HTTP in badly cut chunks.
//
// `fixtures/recorded_streams` holds what each provider sent for the same short
// prompt, with identifiers and encrypted blobs replaced. Framing is untouched:
// Gemini ends lines with CRLF, Anthropic pads its JSON and sends pings. The
// network may cut such a stream inside a character, a field or a line ending,
// and a driver must not let that show.

use everruns_contracts::driver_registry::{LlmCallConfig, LlmStreamEvent, Message, MessageRole};
use everruns_contracts::{BearerAuth, ChatDriver, Provider};
use everruns_drivers::anthropic::AnthropicChatDriver;
use everruns_drivers::gemini::GeminiChatDriver;
use everruns_drivers::openai::{OpenAIChatDriver, OpenAICompletionsChatDriver};
use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves `body` once, every `size` bytes as an HTTP chunk of their own.
async fn serve(body: &'static [u8], size: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (mut request, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            let read = socket.read(&mut buf).await.unwrap();
            request.extend_from_slice(&buf[..read]);
            let text = String::from_utf8_lossy(&request).to_lowercase();
            let Some((head, _)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
                .unwrap();
            if request.len() >= head.len() + 4 + length {
                break;
            }
        }
        let mut reply = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        for chunk in body.chunks(size) {
            reply.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
            reply.extend_from_slice(chunk);
            reply.extend_from_slice(b"\r\n");
        }
        reply.extend_from_slice(b"0\r\n\r\n");
        socket.write_all(&reply).await.unwrap();
    });
    url
}

async fn check<D: ChatDriver + 'static>(driver: fn() -> D, model: &str, body: &'static [u8]) {
    let mut whole = None;
    for size in [body.len(), 1, 2, 3, 7, 64, 1000] {
        let provider = Provider::new("test", driver())
            .base_url(serve(body, size).await)
            .auth(BearerAuth::new("synthetic-key"));
        let mut stream = provider
            .chat_completion_stream(
                vec![Message::text(MessageRole::User, "go")],
                &LlmCallConfig::new(model),
            )
            .await
            .unwrap();
        let (mut text, mut calls, mut events, mut done) = (String::new(), vec![], vec![], false);
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            events.push(format!("{event:?}"));
            match event {
                LlmStreamEvent::TextDelta(delta) => text.push_str(&delta),
                LlmStreamEvent::ToolCalls(batch) => calls.extend(batch),
                LlmStreamEvent::Done(_) => done = true,
                LlmStreamEvent::Error(error) => panic!("{model}, {size}-byte chunks: {error}"),
                _ => {}
            }
        }
        assert!(text.contains("Їжак 🦔 спить."), "{model}, {size}: {text:?}");
        assert_eq!(calls.len(), 1, "{model}, {size}");
        assert_eq!(calls[0].name, "weather");
        assert_eq!(calls[0].arguments, serde_json::json!({"city": "Львів"}));
        assert!(done, "{model}, {size}");
        let whole = whole.get_or_insert_with(|| events.clone());
        assert_eq!(&events, whole, "{model}, {size}-byte chunks");
    }
}

#[tokio::test]
async fn anthropic_messages() {
    let body = include_bytes!("fixtures/recorded_streams/anthropic.sse");
    check(AnthropicChatDriver::new, "claude-haiku-5-5", body).await;
}

#[tokio::test]
async fn openai_responses() {
    let body = include_bytes!("fixtures/recorded_streams/openai_responses.sse");
    check(OpenAIChatDriver::new, "gpt-6-luna", body).await;
}

#[tokio::test]
async fn chat_completions_from_openrouter() {
    let body = include_bytes!("fixtures/recorded_streams/openrouter_chat.sse");
    check(OpenAICompletionsChatDriver::new, "openai/gpt-6-luna", body).await;
}

#[tokio::test]
async fn gemini_with_crlf_line_endings() {
    let body = include_bytes!("fixtures/recorded_streams/gemini.sse");
    assert!(
        body.windows(4).any(|w| w == b"\r\n\r\n"),
        "the recording lost its CRLFs"
    );
    check(GeminiChatDriver::new, "gemini-4-hydrogen", body).await;
}
