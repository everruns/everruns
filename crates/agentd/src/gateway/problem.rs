//! Every refusal of the public API as one problem document (RFC 9457), in the
//! shape the control plane's API answers.
//!
//! Decision: handlers keep answering a status and a message, and this layer
//! gives that answer its code, next step, reference link and request ID. One
//! place decides the shape, so no route can forget it. A handler that needs
//! another code answers its own document, which passes through unchanged.
//! Routes between nodes have no such layer: their callers go by the status.

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::error_codes::{self, ErrorCode};
use serde_json::{Value, json};

const REQUEST_ID: &str = "x-request-id";
const MAX_TEXT: usize = 64 * 1024;

/// Answer refusals as problem documents, and tell the caller of a 429 when to
/// retry.
///
/// Decision: one retry hint for every 429 (the shard's own, rounded up to
/// seconds).
pub(crate) async fn documents(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let request_id = request_id(request.headers());
    let mut response = next.run(request).await;
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return response;
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        let seconds = crate::pressure::RETRY_AFTER_MS.div_ceil(1000);
        response
            .headers_mut()
            .entry(RETRY_AFTER)
            .or_insert_with(|| HeaderValue::from(seconds));
    }
    if method == Method::HEAD || !is_text(response.headers()) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let text = match axum::body::to_bytes(body, MAX_TEXT).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "error body could not be read");
            String::new()
        }
    };
    if status.is_server_error() {
        let fault = anyhow::anyhow!(text.clone());
        tracing::error!(%method, path, %status, request_id, error = %fault.with_causes(), "request failed");
    }
    let code = code_for(&method, &path, status);
    let retry_after = parts
        .headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok());
    let document = document(status, code, &text, &request_id, retry_after);
    parts.headers.remove(CONTENT_LENGTH);
    parts.headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        parts.headers.insert(REQUEST_ID, value);
    }
    Response::from_parts(parts, Body::from(document.to_string()))
}

/// The caller's request ID when it is one a log line can carry, else a new one.
fn request_id(headers: &HeaderMap) -> String {
    headers
        .get(REQUEST_ID)
        .and_then(|value| value.to_str().ok())
        .filter(|id| {
            (1..=128).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned)
}

/// Text, or no body at all.
fn is_text(headers: &HeaderMap) -> bool {
    headers.get(CONTENT_TYPE).is_none_or(|value| {
        value
            .to_str()
            .is_ok_and(|value| value.starts_with("text/plain"))
    })
}

fn code_for(method: &Method, path: &str, status: StatusCode) -> &'static ErrorCode {
    let pushes_agent = method == Method::PUT && path.rsplit('/').nth(1) == Some("agents");
    match status {
        StatusCode::TOO_MANY_REQUESTS => &error_codes::SHARD_BUSY,
        StatusCode::BAD_REQUEST if pushes_agent => &error_codes::INVALID_AGENT,
        status => error_codes::for_status(status.as_u16()),
    }
}

pub(crate) fn document(
    status: StatusCode,
    code: &ErrorCode,
    detail: &str,
    request_id: &str,
    retry_after: Option<u64>,
) -> Value {
    // THREAT[TM-API-005]: a fault's own words stay in the log.
    let detail = if status == StatusCode::INTERNAL_SERVER_ERROR {
        "Internal server error"
    } else {
        detail.trim()
    };
    let mut document = json!({
        "type": code.reference_url(),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code.code,
        "request_id": request_id,
    });
    if !detail.is_empty() {
        document["detail"] = detail.into();
    }
    if let Some(seconds) = retry_after {
        document["retry_after_seconds"] = seconds.into();
    }
    if !code.is_general() {
        document["allowed_actions"] = json!([{
            "rel": "help",
            "hint": code.next_step,
            "href": code.reference_url(),
        }]);
    }
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::{get, put};
    use tower::ServiceExt as _;

    async fn answer(method: &str, uri: &str) -> (HeaderMap, Value) {
        let app = Router::new()
            .route(
                "/busy",
                get(|| async { (StatusCode::TOO_MANY_REQUESTS, "shard 3 is short of memory") }),
            )
            .route(
                "/fault",
                get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "disk /secret/path") }),
            )
            .route(
                "/v1/agents/{id}",
                put(|| async { (StatusCode::BAD_REQUEST, "agent: unknown field `modle`") }),
            )
            .route(
                "/own",
                get(|| async { (StatusCode::CONFLICT, axum::Json(json!({"code": "mine"}))) }),
            )
            .layer(axum::middleware::from_fn(documents));
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(REQUEST_ID, "req-1")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_TEXT)
            .await
            .unwrap();
        (headers, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn refusals_say_what_happened_and_what_to_do() {
        let (headers, busy) = answer("GET", "/busy").await;
        assert_eq!(headers[CONTENT_TYPE], "application/problem+json");
        assert_eq!(busy["code"], "shard_busy");
        assert_eq!(busy["detail"], "shard 3 is short of memory");
        assert_eq!(busy["request_id"], "req-1");
        assert!(busy["retry_after_seconds"].as_u64().is_some_and(|s| s > 0));
        assert_eq!(
            busy["allowed_actions"][0]["hint"],
            error_codes::SHARD_BUSY.next_step
        );

        let (_, agent) = answer("PUT", "/v1/agents/triage").await;
        assert_eq!(agent["code"], "invalid_agent");
        assert_eq!(agent["detail"], "agent: unknown field `modle`");
    }

    #[tokio::test]
    async fn a_faults_words_stay_out_of_the_answer() {
        let (_, fault) = answer("GET", "/fault").await;
        assert_eq!(fault["detail"], "Internal server error");
        assert_eq!(fault["code"], "internal_error");
        assert!(!fault.to_string().contains("secret"));
    }

    #[tokio::test]
    async fn a_handlers_own_document_and_unknown_routes() {
        let (_, own) = answer("GET", "/own").await;
        assert_eq!(own, json!({"code": "mine"}));
        let (_, missing) = answer("GET", "/nowhere").await;
        assert_eq!(missing["code"], "not_found");
    }
}
