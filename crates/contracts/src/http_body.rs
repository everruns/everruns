//! Reading an HTTP response's body with a bound.
//!
//! Decision (2026-12-04 hardening): an error body is read only for a message
//! or a log line, yet `Response::text` reads it whole. A broken or hostile
//! upstream answering a large error page then lands entirely in memory, once
//! per failing call. Error bodies are read up to [`ERROR_BODY_MAX`].

/// Bytes of an error body kept at most: enough for any provider's error
/// JSON, which callers still parse to classify the failure.
pub const ERROR_BODY_MAX: usize = 16 * 1024;

/// `response`'s body as text, at most [`ERROR_BODY_MAX`] bytes of it (cut
/// ones end in `…`); empty when it cannot be read. Not on wasm32, which has
/// no `reqwest` (its transport reads through `HttpResponse::error_text`).
#[cfg(not(target_arch = "wasm32"))]
pub async fn error_text(response: reqwest::Response) -> String {
    capped_text(response, ERROR_BODY_MAX).await
}

/// `response`'s body as text, at most `max` bytes of it.
#[cfg(not(target_arch = "wasm32"))]
pub async fn capped_text(mut response: reqwest::Response, max: usize) -> String {
    let mut body = Vec::new();
    let mut cut = false;
    while let Ok(Some(chunk)) = response.chunk().await {
        let room = max.saturating_sub(body.len());
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            cut = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let mut text = String::from_utf8_lossy(&body).into_owned();
    if cut {
        // A cut can split a character; lossy decoding already replaced it.
        text.push('…');
    }
    text
}

// Built with `http`, which brings the `http` crate the fixture uses.
#[cfg(all(test, feature = "http"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_large_error_body_is_cut_and_a_small_one_kept() {
        let large = reqwest::Response::from(http::Response::new("x".repeat(ERROR_BODY_MAX * 4)));
        let text = error_text(large).await;
        assert_eq!(text.chars().count(), ERROR_BODY_MAX + 1);
        assert!(text.ends_with('…'));
        let small = reqwest::Response::from(http::Response::new("{\"error\":\"nope\"}"));
        assert_eq!(error_text(small).await, "{\"error\":\"nope\"}");
    }
}
