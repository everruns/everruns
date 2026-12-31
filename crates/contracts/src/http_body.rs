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

/// Why a server refused a request: its words, the next step and the code of
/// its problem document (`crate::error_codes`), or its plain text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refusal {
    pub message: String,
    pub code: Option<&'static crate::error_codes::ErrorCode>,
    pub next_step: Option<String>,
}

impl Refusal {
    pub fn of(body: &str) -> Self {
        let text = body.trim();
        let Ok(serde_json::Value::Object(problem)) = serde_json::from_str(text) else {
            return Self {
                message: text.to_owned(),
                ..Self::default()
            };
        };
        let word = |name: &str| problem.get(name).and_then(|value| value.as_str());
        Self {
            // A JSON body of another shape is still the only words there are.
            message: word("detail").or(word("title")).unwrap_or(text).to_owned(),
            code: word("code").and_then(crate::error_codes::find),
            next_step: problem
                .get("allowed_actions")
                .and_then(|actions| actions.as_array())
                .into_iter()
                .flatten()
                .find_map(|action| action["hint"].as_str())
                .map(str::to_owned),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        match &self.next_step {
            Some(step) => write!(f, "\n{step}"),
            None => Ok(()),
        }
    }
}

/// `response`'s body, read as a [`Refusal`].
#[cfg(not(target_arch = "wasm32"))]
pub async fn refusal(response: reqwest::Response) -> Refusal {
    Refusal::of(&error_text(response).await)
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

    #[test]
    fn a_refusal_reads_problem_documents_and_plain_text() {
        let refusal = Refusal::of(
            r#"{"title":"Conflict","detail":"already answered","code":"conflict",
                "allowed_actions":[{"rel":"help","hint":"Read it again."}]}"#,
        );
        assert_eq!(refusal.to_string(), "already answered\nRead it again.");
        assert_eq!(refusal.code.map(|code| code.code), Some("conflict"));
        assert_eq!(Refusal::of(" no session x\n").to_string(), "no session x");
        assert_eq!(Refusal::of("[1]").message, "[1]");
        assert_eq!(Refusal::of("").to_string(), "");
    }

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
