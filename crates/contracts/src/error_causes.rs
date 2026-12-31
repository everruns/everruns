//! Rendering an error together with everything that caused it, for logs.
//!
//! `error = %e` prints only the outermost message: an anyhow error with
//! context logs "create session" and drops "connection refused" underneath.
//! [`WithCauses::with_causes`] prints the whole chain on one line, and a CI
//! check requires it in log lines.
//!
//! Decision: the rendering strips credentials. A cause is written by whichever
//! library failed, and an HTTP client puts the whole request URL in its error,
//! query-string keys included. The chain is for logs only. What a caller sees
//! is decided separately.
//!
//! `everruns-durable` keeps a local copy, since it takes no `everruns-*`
//! dependencies.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::secret_scrub::{REDACTED, scrub_secrets};

/// Longest rendering in bytes. A provider can answer with a whole HTML page.
const MAX_RENDERED_BYTES: usize = 4 * 1024;

/// Query strings carry keys, signatures and OAuth codes under names no
/// pattern list can know, so all of a URL after `?` goes.
#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
static URL_QUERY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://[^\s?"'<>]+)\?[^\s"'<>)]+"#)
        .expect("valid URL query regex")
});

/// An error and its causes, rendered when displayed.
///
/// Returned by [`WithCauses::with_causes`]. It borrows the error and does no
/// work until something prints it, so a disabled log level costs nothing.
pub struct Causes<'a>(Inner<'a>);

enum Inner<'a> {
    Error(&'a (dyn Error + 'a)),
    Text(Cow<'a, str>),
}

impl<'a> Causes<'a> {
    /// For a type that is used as a failure without being an `Error`.
    pub(crate) fn text(text: impl Into<Cow<'a, str>>) -> Self {
        Self(Inner::Text(text.into()))
    }
}

impl fmt::Display for Causes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = match &self.0 {
            Inner::Error(error) => chain(*error),
            Inner::Text(text) => text.to_string(),
        };
        text = scrub_secrets(&URL_QUERY.replace_all(&text, format!("${{1}}?{REDACTED}")));
        if text.len() > MAX_RENDERED_BYTES {
            text.truncate(text.floor_char_boundary(MAX_RENDERED_BYTES));
            text.push_str(" (cut)");
        }
        f.write_str(&text)
    }
}

impl fmt::Debug for Causes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Join the messages, outermost first. Many error types repeat their source in
/// their own message, so a cause already spelled out is not printed again.
fn chain(error: &(dyn Error + '_)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let message = cause.to_string();
        if !text.contains(&message) {
            text.push_str(": ");
            text.push_str(&message);
        }
        source = cause.source();
    }
    text
}

/// Print an error with its causes: `tracing::warn!(error = %e.with_causes(), "...")`.
///
/// Implemented for every [`std::error::Error`], for `anyhow::Error`, and for
/// text, where there is no cause to add but credentials are still stripped.
/// `Kind` only tells those groups apart for the compiler and is always
/// inferred.
///
/// ```
/// use anyhow::Context as _;
/// use everruns_contracts::error_causes::WithCauses as _;
///
/// let error = Err::<(), _>(std::io::Error::other("disk full"))
///     .context("save session")
///     .unwrap_err();
///
/// assert_eq!(error.to_string(), "save session");
/// assert_eq!(error.with_causes().to_string(), "save session: disk full");
/// ```
pub trait WithCauses<Kind> {
    /// This error followed by its causes, with credentials removed.
    fn with_causes(&self) -> Causes<'_>;
}

/// [`WithCauses`] for a concrete error type.
#[doc(hidden)]
pub enum Concrete {}
/// [`WithCauses`] for `anyhow::Error` and boxed errors.
#[doc(hidden)]
pub enum Dynamic {}
/// [`WithCauses`] for a message that is already text.
#[doc(hidden)]
pub enum Text {}

impl<E: Error> WithCauses<Concrete> for E {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(self))
    }
}

impl WithCauses<Dynamic> for anyhow::Error {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(&**self))
    }
}

impl WithCauses<Dynamic> for dyn Error + Send + Sync {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(self))
    }
}

impl WithCauses<Dynamic> for dyn Error {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(self))
    }
}

impl WithCauses<Text> for str {
    fn with_causes(&self) -> Causes<'_> {
        Causes::text(self)
    }
}

// For a generic function that takes the error by value.
impl WithCauses<Text> for &str {
    fn with_causes(&self) -> Causes<'_> {
        Causes::text(*self)
    }
}

impl WithCauses<Text> for String {
    fn with_causes(&self) -> Causes<'_> {
        Causes::text(self)
    }
}

/// Log a failure whose details the caller will not see, then pass it on.
///
/// For a `map_err(|_| ...)` that answers with a fixed message: without this the
/// cause is gone, and the answer says only that something is unavailable.
///
/// ```
/// use everruns_contracts::error_causes::LogFault as _;
///
/// fn load() -> Result<String, &'static str> {
///     std::fs::read_to_string("/nonexistent")
///         .log_fault("read settings")
///         .map_err(|_| "Settings unavailable")
/// }
/// assert_eq!(load(), Err("Settings unavailable"));
/// ```
pub trait LogFault<Kind>: Sized {
    /// Log an `Err` with its causes, naming the `operation` that failed and
    /// the line that called this.
    #[track_caller]
    fn log_fault(self, operation: &'static str) -> Self;
}

impl<T, Kind, E: WithCauses<Kind>> LogFault<Kind> for Result<T, E> {
    #[track_caller]
    fn log_fault(self, operation: &'static str) -> Self {
        if let Err(error) = &self {
            let at = std::panic::Location::caller();
            tracing::error!(operation, %at, error = %error.with_causes(), "operation failed");
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context as _;

    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("query failed: {0}")]
    struct Repeats(#[source] std::io::Error);

    #[derive(Debug, thiserror::Error)]
    #[error("query failed")]
    struct Hides(#[source] std::io::Error);

    fn io() -> std::io::Error {
        std::io::Error::other("connection refused")
    }

    #[test]
    fn every_kind_of_error_prints_its_causes() {
        let wrapped = Err::<(), _>(Hides(io()))
            .context("create session")
            .unwrap_err();
        assert_eq!(
            wrapped.with_causes().to_string(),
            "create session: query failed: connection refused"
        );
        assert_eq!(
            Hides(io()).with_causes().to_string(),
            "query failed: connection refused"
        );
        let boxed: Box<dyn Error + Send + Sync> = Box::new(Hides(io()));
        assert_eq!(
            boxed.with_causes().to_string(),
            "query failed: connection refused"
        );
        assert_eq!(
            String::from("plain text").with_causes().to_string(),
            "plain text"
        );
    }

    #[test]
    fn a_cause_the_message_already_names_is_printed_once() {
        assert_eq!(
            Repeats(io()).with_causes().to_string(),
            "query failed: connection refused"
        );
    }

    #[test]
    fn credentials_never_reach_the_rendering() {
        let error = anyhow::anyhow!(
            "error sending request for url (https://u:hunter2@api.example.com/v1/models?key=AIzaSyShort&alt=sse)"
        )
        .context("Bearer abcdefghijklmnopqrstuvwxyz was refused");
        let text = error.with_causes().to_string();
        for secret in ["hunter2", "AIzaSyShort", "abcdefghijklmnop"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(
            text.contains("api.example.com/v1/models?[REDACTED])"),
            "{text}"
        );
    }

    #[test]
    fn a_huge_message_is_cut_on_a_character() {
        let text = "é".repeat(MAX_RENDERED_BYTES).with_causes().to_string();
        assert!(text.len() < MAX_RENDERED_BYTES + 16);
        assert!(text.ends_with(" (cut)"));
    }
}
