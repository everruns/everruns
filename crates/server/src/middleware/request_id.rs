// Request ID middleware
//
// Extracts X-Request-ID from incoming request or generates a UUID v4.
// Stores the ID in request extensions for downstream handlers.
// Echoes the ID in the X-Request-ID response header.
//
// Also keeps the ID for the length of the request in a task-local, so an error
// built deep inside a handler can quote it (`current_request_id`) without every
// function on the way passing it along.
//
// Must sit outside (wrap) TraceLayer so the span has the ID when created.

use axum::http::{HeaderName, HeaderValue, Request, Response};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use tower::{Layer, Service};
use uuid::Uuid;

pub static REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

/// Opaque per-request correlation ID stored in request extensions.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

tokio::task_local! {
    static CURRENT: String;
}

/// The ID of the HTTP request this task is answering, or `None` outside one
/// (background work, a spawned task, a unit test).
pub fn current_request_id() -> Option<String> {
    CURRENT.try_with(Clone::clone).ok()
}

/// What a caller without a JSON problem body is told about a fault: nothing of
/// the cause, and the ID that finds it in the logs.
///
/// THREAT[TM-API-005]: never add the error itself here.
pub fn internal_error_message() -> String {
    match current_request_id() {
        Some(id) => format!("Internal server error (request ID: {id})"),
        None => "Internal server error".to_string(),
    }
}

#[derive(Clone, Default)]
pub struct RequestIdLayer;

impl<S> Layer<S> for RequestIdLayer {
    type Service = RequestIdService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        RequestIdService { inner }
    }
}

#[derive(Clone)]
pub struct RequestIdService<S> {
    inner: S,
}

impl<S, ReqBody, ResBody> Service<Request<ReqBody>> for RequestIdService<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>> + Send + 'static,
    S::Future: Send + 'static,
    ReqBody: Send + 'static,
    ResBody: Send + 'static,
{
    type Response = Response<ResBody>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response<ResBody>, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: Request<ReqBody>) -> Self::Future {
        const MAX_REQUEST_ID_LEN: usize = 256;
        let request_id = req
            .headers()
            .get(&REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.len() <= MAX_REQUEST_ID_LEN)
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        req.extensions_mut().insert(RequestId(request_id.clone()));

        let fut = CURRENT.scope(request_id.clone(), self.inner.call(req));

        Box::pin(async move {
            let mut response = fut.await?;
            if let Ok(val) = HeaderValue::from_str(&request_id) {
                response
                    .headers_mut()
                    .insert(REQUEST_ID_HEADER.clone(), val);
            }
            Ok(response)
        })
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::routing::get;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn a_handler_can_quote_the_id_the_response_echoes() {
        let app = Router::new()
            .route("/", get(|| async { internal_error_message() }))
            .layer(RequestIdLayer);
        let request = Request::builder()
            .uri("/")
            .header(&REQUEST_ID_HEADER, "req-1")
            .body(Body::empty())
            .unwrap();

        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.headers()[&REQUEST_ID_HEADER], "req-1");
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(body, "Internal server error (request ID: req-1)");
        assert_eq!(current_request_id(), None);
    }
}
