//! Rendering an error together with everything that caused it, for logs.
//!
//! `error = %e` prints only the outermost message and drops what caused it.
//! [`WithCauses::with_causes`] prints the whole chain on one line, and a CI
//! check requires it in log lines.
//!
//! Decision: this is a local copy of `everruns_contracts::error_causes`, not a
//! dependency on it, for the same reason as `persistence::db_failure`:
//! `everruns-durable` takes no `everruns-*` dependencies. It strips credentials
//! from URLs only. The errors logged here come from stores and the engine
//! itself; what an activity reports is already text.

use std::error::Error;
use std::fmt;

const REDACTED: &str = "[REDACTED]";

/// An error and its causes, rendered when displayed.
pub(crate) struct Causes<'a>(Inner<'a>);

enum Inner<'a> {
    Error(&'a (dyn Error + 'a)),
    Text(&'a str),
}

impl fmt::Display for Causes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Inner::Error(error) => f.write_str(&strip_url_secrets(&chain(error))),
            Inner::Text(text) => f.write_str(&strip_url_secrets(text)),
        }
    }
}

/// Join the messages, outermost first, leaving out a cause the message above it
/// already spells out.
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

/// Replace the userinfo and the query string of every URL in `text`.
fn strip_url_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || "\"'<>)".contains(c))
            .unwrap_or(after.len());
        let (url, tail) = after.split_at(end);
        let (address, query) = match url.split_once('?') {
            Some((address, _)) => (address, true),
            None => (url, false),
        };
        let host_end = address.find('/').unwrap_or(address.len());
        match address[..host_end].rfind('@') {
            Some(userinfo) => {
                out.push_str(REDACTED);
                out.push_str(&address[userinfo..]);
            }
            None => out.push_str(address),
        }
        if query {
            out.push('?');
            out.push_str(REDACTED);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Print an error with its causes: `tracing::warn!(error = %e.with_causes(), "...")`.
///
/// `Kind` tells errors, boxed errors and text apart for the compiler and is
/// always inferred.
pub(crate) trait WithCauses<Kind> {
    /// This error followed by its causes, with URL credentials removed.
    fn with_causes(&self) -> Causes<'_>;
}

pub(crate) enum Concrete {}
pub(crate) enum Dynamic {}
pub(crate) enum Text {}

impl<E: Error> WithCauses<Concrete> for E {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(self))
    }
}

// Reached through deref from `anyhow::Error` and boxed errors.
impl WithCauses<Dynamic> for dyn Error + Send + Sync {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Error(self))
    }
}

impl WithCauses<Text> for str {
    fn with_causes(&self) -> Causes<'_> {
        Causes(Inner::Text(self))
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context as _;

    use super::*;

    #[test]
    fn causes_are_printed_once_and_in_order() {
        let error = Err::<(), _>(std::io::Error::other("connection refused"))
            .context("claim tasks")
            .unwrap_err();
        assert_eq!(
            error.with_causes().to_string(),
            "claim tasks: connection refused"
        );
        assert_eq!("plain text".with_causes().to_string(), "plain text");
    }

    #[test]
    fn url_credentials_are_stripped() {
        assert_eq!(
            "at postgres://u:pw@db:5432/app?sslkey=x) and nats://t@n end"
                .with_causes()
                .to_string(),
            "at postgres://[REDACTED]@db:5432/app?[REDACTED]) and nats://[REDACTED]@n end"
        );
    }
}
