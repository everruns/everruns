use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use everruns_contracts::error_causes::WithCauses as _;
use futures_util::{StreamExt, stream};
use http_body_util::{BodyStream, StreamBody};

use super::common::ErrorResponse;

const MAX_RETRY_METADATA_RESPONSE_BYTES: usize = 64 * 1024;

/// Apply standard headers to JSON problem responses.
///
/// Rewrites `Content-Type` to `application/problem+json`, per RFC 9457, and
/// mirrors `retry_after_seconds` into the standard `Retry-After` header.
/// Retry metadata inspection is limited to small, fixed-size response bodies.
/// Bodies and existing retry headers are preserved unchanged.
///
/// A handler that failed with a bare status has no body at all, so the caller
/// could not tell a fault from a proxy's answer. It gets a minimal problem
/// document carrying the request ID. So does one that failed with plain text,
/// which is what the framework answers to a body or query it cannot read: the
/// text becomes the `detail`.
pub async fn standard_error_headers(req: Request, next: Next) -> Response {
    let wants_body = req.method() != Method::HEAD;
    let mut response = next.run(req).await;
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return response;
    }
    if wants_body
        && !response.headers().contains_key(header::CONTENT_TYPE)
        && response.body().size_hint().exact() == Some(0)
    {
        let (_, problem) = ErrorResponse::default().into_response(status);
        if let Ok(body) = serde_json::to_vec(&problem.0) {
            response.headers_mut().remove(header::CONTENT_LENGTH);
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/problem+json"),
            );
            *response.body_mut() = Body::from(body);
        }
        return response;
    }
    let small = response
        .body()
        .size_hint()
        .exact()
        .is_some_and(|size| size <= MAX_RETRY_METADATA_RESPONSE_BYTES as u64);
    if wants_body && small && has_media_type(&response, "text/plain") {
        let (mut parts, body) = response.into_parts();
        let text = match axum::body::to_bytes(body, MAX_RETRY_METADATA_RESPONSE_BYTES).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "error body could not be read");
                String::new()
            }
        };
        let (_, problem) = ErrorResponse::new(text).into_response(status);
        let body = serde_json::to_vec(&problem.0).unwrap_or_default();
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        return Response::from_parts(parts, Body::from(body));
    }
    if !has_media_type(&response, "application/json") {
        return response;
    }

    let body_size = response.body().size_hint().exact();
    let (mut parts, body) = response.into_parts();
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    if parts.headers.contains_key(header::RETRY_AFTER)
        || !matches!(
            status,
            axum::http::StatusCode::TOO_MANY_REQUESTS | axum::http::StatusCode::SERVICE_UNAVAILABLE
        )
    {
        return Response::from_parts(parts, body);
    }
    let Some(body_size) = body_size else {
        return Response::from_parts(parts, body);
    };
    if body_size > MAX_RETRY_METADATA_RESPONSE_BYTES as u64 {
        return Response::from_parts(parts, body);
    }

    let (bytes, body) = inspect_body_preserving_frames(body, body_size as usize).await;
    if let Some(bytes) = bytes
        && let Ok(problem) = serde_json::from_slice::<ErrorResponse>(&bytes)
        && let Some(seconds) = problem.retry_after_seconds
        && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
    {
        parts.headers.insert(header::RETRY_AFTER, value);
    }
    Response::from_parts(parts, body)
}

fn has_media_type(response: &Response, expected: &str) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(expected))
}

async fn inspect_body_preserving_frames(body: Body, capacity: usize) -> (Option<Vec<u8>>, Body) {
    let mut body_stream = BodyStream::new(body);
    let mut frames = Vec::new();
    let mut bytes = Vec::with_capacity(capacity);

    while let Some(result) = body_stream.next().await {
        match result {
            Ok(frame) => {
                if let Some(data) = frame.data_ref() {
                    if data.len() > capacity.saturating_sub(bytes.len()) {
                        frames.push(frame);
                        let replay = stream::iter(frames.into_iter().map(Ok::<_, axum::Error>))
                            .chain(body_stream);
                        return (None, Body::new(StreamBody::new(replay)));
                    }
                    bytes.extend_from_slice(data);
                }
                frames.push(frame);
            }
            Err(error) => {
                let replay = stream::iter(frames.into_iter().map(Ok::<_, axum::Error>))
                    .chain(stream::once(async { Err(error) }))
                    .chain(body_stream);
                return (None, Body::new(StreamBody::new(replay)));
            }
        }
    }

    let replay = stream::iter(frames.into_iter().map(Ok::<_, axum::Error>));
    (Some(bytes), Body::new(StreamBody::new(replay)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::{Bytes, to_bytes};
    use axum::http::StatusCode;
    use axum::routing::get;
    use tower::ServiceExt;

    #[tokio::test]
    async fn oversized_json_error_preserves_status_and_body() {
        const FORMER_INSPECTION_LIMIT: usize = 16 * 1024 * 1024;
        let mut payload = Vec::with_capacity(FORMER_INSPECTION_LIMIT + 32);
        payload.extend_from_slice(br#"{"detail":""#);
        payload.extend(std::iter::repeat_n(b'x', FORMER_INSPECTION_LIMIT + 1));
        payload.extend_from_slice(br#""}"#);
        let expected = Bytes::from(payload);
        let handler_body = expected.clone();
        let app = Router::new()
            .route(
                "/",
                get(move || {
                    let body = handler_body.clone();
                    async move {
                        Response::builder()
                            .status(StatusCode::SERVICE_UNAVAILABLE)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(body))
                            .unwrap()
                    }
                }),
            )
            .layer(axum::middleware::from_fn(standard_error_headers));

        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/problem+json"
        );
        let actual = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn a_bare_status_gets_a_problem_body_with_the_request_id() {
        let app = Router::new()
            .route(
                "/",
                get(|| async { StatusCode::INTERNAL_SERVER_ERROR }).post(|| async {
                    ErrorResponse::new("no").into_response(StatusCode::BAD_REQUEST)
                }),
            )
            .layer(axum::middleware::from_fn(standard_error_headers))
            .layer(crate::middleware::RequestIdLayer);
        for (method, status, title) in [
            ("GET", 500, "Internal Server Error"),
            ("POST", 400, "Bad Request"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri("/")
                .header("x-request-id", "req-1")
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "application/problem+json"
            );
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            let problem: ErrorResponse = serde_json::from_slice(&body).unwrap();
            assert_eq!(problem.request_id.as_deref(), Some("req-1"));
            assert_eq!(problem.title, title);
        }
    }

    #[tokio::test]
    async fn plain_text_errors_become_problem_documents() {
        let app = Router::new()
            .route(
                "/",
                get(|| async { (StatusCode::NOT_FOUND, "No such session".to_string()) })
                    .post(|_: axum::Json<u32>| async { "read" }),
            )
            .layer(axum::middleware::from_fn(standard_error_headers));
        for (method, status, detail, code) in [
            ("GET", 404, "No such session", "not_found"),
            ("POST", 415, "Content-Type", "unsupported_media_type"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri("/")
                .body(Body::from("{"))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "application/problem+json"
            );
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            let problem: ErrorResponse = serde_json::from_slice(&body).unwrap();
            assert!(problem.detail.unwrap().contains(detail));
            assert_eq!(problem.code.as_deref(), Some(code));
        }
    }

    #[tokio::test]
    async fn existing_retry_after_header_is_preserved() {
        let expected = Bytes::from_static(
            br#"{"title":"Service Unavailable","status":503,"retry_after_seconds":1}"#,
        );
        let handler_body = expected.clone();
        let app = Router::new()
            .route(
                "/",
                get(move || {
                    let body = handler_body.clone();
                    async move {
                        Response::builder()
                            .status(StatusCode::SERVICE_UNAVAILABLE)
                            .header(header::CONTENT_TYPE, "application/json")
                            .header(header::RETRY_AFTER, "17")
                            .body(Body::from(body))
                            .unwrap()
                    }
                }),
            )
            .layer(axum::middleware::from_fn(standard_error_headers));

        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "17");
        let actual = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn inspection_failure_preserves_status_body_and_error() {
        let source = stream::iter(vec![
            Ok::<_, std::io::Error>(Bytes::from_static(b"before")),
            Err(std::io::Error::other("body read failed")),
            Ok(Bytes::from_static(b"after")),
        ]);
        let (inspected, replayed) =
            inspect_body_preserving_frames(Body::from_stream(source), 11).await;
        assert!(inspected.is_none());

        let response = Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(replayed)
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let mut frames = BodyStream::new(response.into_body());
        assert_eq!(
            frames.next().await.unwrap().unwrap().data_ref().unwrap(),
            "before"
        );
        assert!(
            frames
                .next()
                .await
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("body read failed")
        );
        assert_eq!(
            frames.next().await.unwrap().unwrap().data_ref().unwrap(),
            "after"
        );
    }
}
