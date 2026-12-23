//! Platform outage marking for tool failures.
//!
//! Decision (user, 2026-12-23, after the Dec 22 egress outage): a tool that
//! fails because a service it needs is unreachable from Everruns must say so
//! plainly. That night GitHub tools said "connect GitHub" and other tools said
//! "an internal error occurred", so agents spent 199 failed calls working
//! around a platform problem. Errors built here carry [`OUTAGE_MARKER`], which
//! the engine's dependency breaker (the core engine's `dependency_outage` module)
//! counts. Only these errors count: an ordinary tool error (a slow site
//! timing out in `web_fetch`, a URL blocked by policy) must never trip a
//! breaker for the whole organization.

/// Marker every platform-outage tool error carries.
pub const OUTAGE_MARKER: &str = "(platform outage)";

/// The error text of a call that failed because `service` was unreachable.
pub fn unreachable_message(service: &str) -> String {
    format!(
        "This tool did not run: {service} could not be reached {OUTAGE_MARKER}. \
         This is a problem on Everruns' side, not this agent's setup, and \
         nothing needs to be connected. Do not work around it."
    )
}

/// Whether a tool error reports a platform outage.
pub fn is_outage_error(error: &str) -> bool {
    error.contains(OUTAGE_MARKER)
}

/// Whether an internal error chain is a network failure to reach a service,
/// as opposed to a bug. Matches only transport failures reqwest, hyper and the
/// credential relay report; anything else stays an internal error.
pub fn is_unreachable_chain(chain: &str) -> bool {
    const TRANSPORT: [&str; 6] = [
        "error sending request",
        "connection refused",
        "dns error",
        "could not be reached",
        "connection reset",
        "tcp connect error",
    ];
    let chain = chain.to_ascii_lowercase();
    TRANSPORT.iter().any(|needle| chain.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outage_errors_are_marked_and_recognised() {
        let message = unreachable_message("GitHub");
        assert!(is_outage_error(&message));
        assert!(message.starts_with("This tool did not run: GitHub could not be reached"));
        assert!(!is_outage_error("Request timed out waiting for the server"));
        assert!(!is_outage_error("URL is blocked by policy"));
    }

    #[test]
    fn only_transport_failures_count_as_unreachable() {
        assert!(is_unreachable_chain(
            "send failed: error sending request for url (https://slack.com/api/chat.postMessage)"
        ));
        assert!(is_unreachable_chain(
            "tcp connect error: Connection refused (os error 111)"
        ));
        assert!(!is_unreachable_chain("invalid_blocks: block text too long"));
        assert!(!is_unreachable_chain("row not found"));
    }
}
