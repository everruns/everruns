// Bedrock Runtime HTTP transport: SigV4-signed JSON requests and the AWS
// event-stream framing of ConverseStream responses.
//
// Decision: the driver speaks the Converse wire format directly instead of
// through `aws-sdk-bedrockruntime`. The SDK, its Smithy runtime and its own
// HTTPS stack cost ~8 MB of the server binary for two operations; signing with
// `aws-sigv4` and framing with `aws-smithy-eventstream` (both AWS-maintained)
// costs ~0.3 MB. Requests go through the shared SSRF-guarded provider client.

use std::time::SystemTime;

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{SignableBody, SignableRequest, SigningSettings, sign};
use aws_sigv4::sign::v4;
use aws_smithy_eventstream::frame::read_message_from;
use aws_smithy_types::event_stream::{HeaderValue, Message as Frame};
use everruns_contracts::error::{AgentLoopError, LlmErrorKind, Result};
use futures::{Stream, StreamExt};
use serde_json::Value;

use crate::bedrock::credential::BedrockCredential;

/// Where request credentials come from.
#[derive(Clone)]
pub(super) enum CredentialSource {
    Static(Credentials),
    #[cfg(feature = "bedrock-default-credentials")]
    Chain(std::sync::Arc<crate::bedrock::default_chain::CachedChain>),
}

impl CredentialSource {
    async fn resolve(&self) -> Result<Credentials> {
        match self {
            Self::Static(credentials) => Ok(credentials.clone()),
            #[cfg(feature = "bedrock-default-credentials")]
            Self::Chain(chain) => chain.credentials().await,
        }
    }
}

/// Signed-request client for one region (or an endpoint override in tests).
#[derive(Clone)]
pub(super) struct Transport {
    credentials: CredentialSource,
    region: String,
    endpoint: String,
}

impl Transport {
    pub fn new(credentials: CredentialSource, region: String) -> Self {
        let endpoint = format!("https://bedrock-runtime.{region}.amazonaws.com");
        Self {
            credentials,
            region,
            endpoint,
        }
    }

    pub fn from_credential(credential: &BedrockCredential) -> Self {
        let credentials = Credentials::new(
            credential.access_key_id.clone(),
            credential.secret_access_key.clone(),
            credential.session_token.clone(),
            None,
            "everruns-bedrock",
        );
        Self::new(
            CredentialSource::Static(credentials),
            credential.region.clone(),
        )
    }

    #[cfg(test)]
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into().trim_end_matches('/').to_string();
        self
    }

    /// POST `body` to `/model/{model}/{operation}`, signed with SigV4. A non-2xx
    /// answer becomes an error carrying the AWS exception code and message.
    pub async fn post(
        &self,
        model: &str,
        operation: &str,
        body: &Value,
    ) -> std::result::Result<reqwest::Response, String> {
        let url = format!(
            "{}/model/{}/{operation}",
            self.endpoint,
            encode_label(model)
        );
        let body = serde_json::to_vec(body).map_err(|error| error.to_string())?;
        let accept = if operation == "converse-stream" {
            "application/vnd.amazon.eventstream"
        } else {
            "application/json"
        };
        let credentials = self
            .credentials
            .resolve()
            .await
            .map_err(|error| error.to_string())?;
        let headers = [("content-type", "application/json"), ("accept", accept)];
        let signed = self.sign(&url, &headers, &body, credentials)?;

        let mut request = everruns_contracts::driver_helpers::shared_streaming_http_client()
            .post(&url)
            .body(body);
        for (name, value) in headers.iter().copied() {
            request = request.header(name, value);
        }
        for (name, value) in signed {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("dispatch failure: {error}"))?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let header_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let payload: Value = response.json().await.unwrap_or(Value::Null);
        let code = header_code.or_else(|| {
            ["code", "__type"]
                .iter()
                .find_map(|key| payload[*key].as_str().map(str::to_string))
        });
        let message = ["message", "Message", "errorMessage"]
            .iter()
            .find_map(|key| payload[*key].as_str());
        Err(match (code.as_deref().map(sanitize_error_code), message) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (Some(code), None) => code.to_string(),
            (None, Some(message)) => format!("HTTP {status}: {message}"),
            (None, None) => format!("HTTP {status}"),
        })
    }

    fn sign(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        credentials: Credentials,
    ) -> std::result::Result<Vec<(String, String)>, String> {
        let identity = credentials.into();
        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name("bedrock")
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .map_err(|error| format!("cannot sign the Bedrock request: {error}"))?
            .into();
        let signable = SignableRequest::new(
            "POST",
            url,
            headers.iter().copied(),
            SignableBody::Bytes(body),
        )
        .map_err(|error| format!("cannot sign the Bedrock request: {error}"))?;
        let (instructions, _) = sign(signable, &params)
            .map_err(|error| format!("cannot sign the Bedrock request: {error}"))?
            .into_parts();
        let (signed_headers, _) = instructions.into_parts();
        Ok(signed_headers
            .into_iter()
            .map(|header| (header.name().to_string(), header.value().to_string()))
            .collect())
    }
}

/// AWS JSON error codes may carry a namespace (`ns#Code`) or a suffix
/// (`Code:http://...`); keep the bare exception name.
fn sanitize_error_code(code: &str) -> &str {
    let code = code.split(':').next().unwrap_or(code);
    code.rsplit('#').next().unwrap_or(code)
}

/// Percent-encode a URI label the way the AWS SDK does: everything but
/// RFC 3986 unreserved characters, so an inference-profile ARN stays one label.
fn encode_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for byte in label.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One decoded ConverseStream event: its `:event-type` and JSON payload.
pub(super) struct StreamEvent {
    pub kind: String,
    pub payload: Value,
}

/// Decode a ConverseStream body into events. An `exception` or `error` frame,
/// a malformed frame or a cut connection ends the stream with an error.
pub(super) fn events(response: reqwest::Response) -> impl Stream<Item = Result<StreamEvent>> {
    let mut body = response.bytes_stream();
    async_stream_lite(move |tx| async move {
        let mut buffer: Vec<u8> = Vec::new();
        loop {
            while buffer.len() >= 4 {
                let length = u32::from_be_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]);
                let length = length as usize;
                if buffer.len() < length {
                    break;
                }
                let frame = read_message_from(&buffer[..length]);
                buffer.drain(..length);
                let event = match frame {
                    Ok(frame) => decode(frame),
                    Err(error) => Err(stream_error(format!("malformed event frame: {error}"))),
                };
                let failed = event.is_err();
                if tx.send(event).await.is_err() || failed {
                    return;
                }
            }
            match body.next().await {
                Some(Ok(chunk)) => buffer.extend_from_slice(&chunk),
                Some(Err(error)) => {
                    let _ = tx
                        .send(Err(stream_error(format!("connection error: {error}"))))
                        .await;
                    return;
                }
                None => {
                    if !buffer.is_empty() {
                        let _ = tx
                            .send(Err(stream_error("stream ended inside an event frame")))
                            .await;
                    }
                    return;
                }
            }
        }
    })
}

fn header<'a>(frame: &'a Frame, name: &str) -> Option<&'a str> {
    frame
        .headers()
        .iter()
        .find(|header| header.name().as_str() == name)
        .and_then(|header| match header.value() {
            HeaderValue::String(value) => Some(value.as_str()),
            _ => None,
        })
}

fn decode(frame: Frame) -> Result<StreamEvent> {
    let payload: Value = serde_json::from_slice(frame.payload()).unwrap_or(Value::Null);
    match header(&frame, ":message-type") {
        Some("event") => Ok(StreamEvent {
            kind: header(&frame, ":event-type")
                .unwrap_or_default()
                .to_string(),
            payload,
        }),
        Some("exception") => {
            let code = header(&frame, ":exception-type").unwrap_or("Exception");
            let message = payload["message"]
                .as_str()
                .or_else(|| payload["Message"].as_str());
            Err(stream_error(match message {
                Some(message) => format!("{code}: {message}"),
                None => code.to_string(),
            }))
        }
        _ => {
            let code = header(&frame, ":error-code").unwrap_or("Error");
            let message = header(&frame, ":error-message").unwrap_or_default();
            Err(stream_error(format!("{code}: {message}")))
        }
    }
}

fn stream_error(message: impl Into<String>) -> AgentLoopError {
    let message = message.into();
    if super::driver::is_too_large(&message) {
        AgentLoopError::request_too_large(message)
    } else {
        AgentLoopError::llm_kind(
            LlmErrorKind::from_error_text(&message),
            format!("Bedrock stream error: {message}"),
        )
    }
}

/// A tiny channel-backed stream builder: runs `body` on a task and yields what
/// it sends. Keeps the decoder free of hand-written `Stream` state machines.
fn async_stream_lite<T, F, Fut>(body: F) -> impl Stream<Item = T>
where
    T: Send + 'static,
    F: FnOnce(tokio::sync::mpsc::Sender<T>) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    tokio::spawn(body(tx));
    tokio_stream::wrappers::ReceiverStream::new(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_encode_like_the_sdk() {
        assert_eq!(
            encode_label("global.amazon.ergo-1.0"),
            "global.amazon.ergo-1.0"
        );
        assert_eq!(
            encode_label("arn:aws:bedrock:us-east-1:1:inference-profile/x"),
            "arn%3Aaws%3Abedrock%3Aus-east-1%3A1%3Ainference-profile%2Fx"
        );
    }

    #[test]
    fn error_codes_lose_namespace_and_suffix() {
        assert_eq!(
            sanitize_error_code("ValidationException:http://internal.amazon.com/x"),
            "ValidationException"
        );
        assert_eq!(
            sanitize_error_code("com.amazon#ThrottlingException"),
            "ThrottlingException"
        );
    }
}
