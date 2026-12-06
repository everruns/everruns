// Console crash reports: the browser posts an error its error boundary caught,
// and the server writes it to its log.
//
// Decision: a render error in the console shows only an error page; the
// browser console that held the stack is gone by the time anyone asks. The
// 2026-12-05 chat crash had no stack anywhere, so the report goes to the
// server log, which the operator already collects. Nothing is stored in the
// database. Like `/v1/platform/user/preferences`, this is a console-internal
// route and stays out of the public API document.
//
// The body is untrusted text from the browser: every field is cut to a fixed
// size and written as a structured log field, never interpreted.

use crate::auth::middleware::AuthUser;
use axum::{Json, http::StatusCode};
use serde::Deserialize;

/// Longest message, path or boundary name kept, in characters.
const MAX_SHORT: usize = 1_000;
/// Longest stack or component stack kept, in characters.
const MAX_STACK: usize = 8_000;

#[derive(Debug, Default, Deserialize)]
pub struct ClientErrorReport {
    /// Which error boundary caught it, such as `chat` or `app`.
    #[serde(default)]
    pub boundary: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub stack: Option<String>,
    #[serde(default)]
    pub component_stack: Option<String>,
    /// Next.js error digest, when the error came from a server render.
    #[serde(default)]
    pub digest: Option<String>,
    /// Console path, without its query string.
    #[serde(default)]
    pub path: String,
    /// Console build that crashed.
    #[serde(default)]
    pub build: Option<String>,
}

fn clip(value: &str, max: usize) -> String {
    match value.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_string(),
    }
}

impl ClientErrorReport {
    /// The report with every field cut to its bound and the path's query dropped.
    pub fn bounded(&self) -> Self {
        let path = self.path.split(['?', '#']).next().unwrap_or_default();
        Self {
            boundary: clip(&self.boundary, MAX_SHORT),
            message: clip(&self.message, MAX_SHORT),
            stack: self.stack.as_deref().map(|s| clip(s, MAX_STACK)),
            component_stack: self.component_stack.as_deref().map(|s| clip(s, MAX_STACK)),
            digest: self.digest.as_deref().map(|s| clip(s, MAX_SHORT)),
            path: clip(path, MAX_SHORT),
            build: self.build.as_deref().map(|s| clip(s, MAX_SHORT)),
        }
    }
}

/// POST /v1/platform/user/client-errors — log a console crash.
pub async fn report_client_error(
    user: AuthUser,
    Json(report): Json<ClientErrorReport>,
) -> StatusCode {
    let report = report.bounded();
    tracing::warn!(
        target: "everruns_server::client_error",
        user_id = %user.id,
        boundary = %report.boundary,
        path = %report.path,
        digest = report.digest.as_deref().unwrap_or(""),
        build = report.build.as_deref().unwrap_or(""),
        stack = report.stack.as_deref().unwrap_or(""),
        component_stack = report.component_stack.as_deref().unwrap_or(""),
        "console crash: {}",
        report.message,
    );
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_fields_are_cut_and_the_query_is_dropped() {
        let report = ClientErrorReport {
            boundary: "chat".into(),
            message: "x".repeat(5_000),
            stack: Some("é".repeat(20_000)),
            path: "/chats/session_1?token=secret#frag".into(),
            ..Default::default()
        }
        .bounded();
        assert_eq!(report.message.chars().count(), MAX_SHORT + 1);
        assert_eq!(report.stack.unwrap().chars().count(), MAX_STACK + 1);
        assert_eq!(report.path, "/chats/session_1");
        assert_eq!(report.boundary, "chat");
    }

    #[test]
    fn short_fields_are_kept_as_sent() {
        let report = ClientErrorReport {
            message: "TypeError: boom".into(),
            path: "/chats".into(),
            ..Default::default()
        }
        .bounded();
        assert_eq!(report.message, "TypeError: boom");
        assert_eq!(report.path, "/chats");
        assert!(report.stack.is_none());
    }
}
