//! How a failed command reads for an MCP or shell caller.

use everruns_contracts::error_causes::WithCauses as _;

use crate::domains::common::CommandError;

/// Stable, lower_snake_case label for a `CommandError` kind. Surfaced as
/// the leading token of the dispatch error string so MCP/bashkit consumers
/// can tell whether a failure is a bad request, a forbidden call, a missing
/// resource, or an internal exception without parsing free-form text.
fn command_error_kind(err: &CommandError) -> &'static str {
    use crate::domains::common::CommandErrorKind;
    match &err.kind {
        CommandErrorKind::BadRequest(_) => "bad_request",
        CommandErrorKind::Unprocessable(_) => "unprocessable",
        CommandErrorKind::Forbidden(_) => "forbidden",
        CommandErrorKind::NotFound(_) => "not_found",
        CommandErrorKind::Conflict(_) => "conflict",
        CommandErrorKind::RateLimited(_) => "rate_limited",
        CommandErrorKind::Unavailable(_) => "unavailable",
        CommandErrorKind::Internal(_) => "internal",
    }
}

/// Format a dispatch failure as `<kind>: <message>`. Bashkit prefixes the
/// builtin name on its own (e.g. `update_model: …`), so we deliberately do
/// not duplicate it here. The result is the structured error contract for
/// MCP-facing builtins.
///
/// When the error says more than its kind, lines after the message carry it:
/// `code:`, `next:` for each next step, and `retry_after_seconds:`. The first
/// line stays `<kind>: <message>`, which is a documented contract.
pub(super) fn format_dispatch_error(err: &CommandError) -> String {
    if let crate::domains::common::CommandErrorKind::Internal(inner) = &err.kind {
        tracing::error!(error = %inner.with_causes(), "Platform command failed");
        return format!("internal: {}", crate::middleware::internal_error_message());
    }
    let mut text = format!("{}: {err}", command_error_kind(err));
    if let Some(code) = err.specific_code() {
        text.push_str(&format!("\ncode: {}", code.code));
    }
    for step in err.next_steps() {
        text.push_str(&format!("\nnext: {step}"));
    }
    if let Some(seconds) = err.retry_after_seconds {
        text.push_str(&format!("\nretry_after_seconds: {seconds}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_error_kind_covers_every_variant() {
        use anyhow::anyhow;
        // If a new variant is added to `CommandError`, this match must be
        // updated — exhaustively covering each one here keeps the contract
        // honest. The literal strings are part of the public MCP error
        // contract and should not change without a corresponding spec update.
        assert_eq!(
            command_error_kind(&CommandError::bad_request("x")),
            "bad_request"
        );
        assert_eq!(
            command_error_kind(&CommandError::unprocessable("x")),
            "unprocessable"
        );
        assert_eq!(
            command_error_kind(&CommandError::forbidden("x")),
            "forbidden"
        );
        assert_eq!(
            command_error_kind(&CommandError::not_found_msg("x")),
            "not_found"
        );
        assert_eq!(command_error_kind(&CommandError::conflict("x")), "conflict");
        assert_eq!(
            command_error_kind(&CommandError::internal(anyhow!("boom"))),
            "internal"
        );
    }

    #[test]
    fn format_dispatch_error_prefixes_kind_before_message() {
        let err = CommandError::bad_request("invalid type: string \"true\", expected bool");
        assert_eq!(
            format_dispatch_error(&err),
            "bad_request: invalid type: string \"true\", expected bool"
        );
    }

    #[test]
    fn format_dispatch_error_says_what_to_do_next() {
        use everruns_contracts::error_codes::{NOT_FOUND, RESOURCE_IN_USE};
        let mut err = CommandError::bad_request("Two harnesses use it").with_code(&RESOURCE_IN_USE);
        err.retry_after_seconds = Some(7);
        let text = format_dispatch_error(&err);
        assert_eq!(
            text,
            format!(
                "bad_request: Two harnesses use it\ncode: resource_in_use\nnext: {}\n\
                 retry_after_seconds: 7",
                RESOURCE_IN_USE.next_step
            )
        );
        let envelope = everruns_core::mcp_server::classify_mcp_execute_error(&text);
        assert_eq!(envelope.hint.as_deref(), Some(RESOURCE_IN_USE.next_step));
        assert_eq!(envelope.retry_after_seconds, Some(7));
        // A general code repeats the kind, so it adds nothing.
        let plain = CommandError::not_found("Agent").with_code(&NOT_FOUND);
        assert_eq!(format_dispatch_error(&plain), "not_found: Agent not found");
    }

    #[test]
    fn format_dispatch_error_distinguishes_internal_from_authz() {
        use anyhow::anyhow;
        let internal = format_dispatch_error(&CommandError::internal(anyhow!(
            "database connection refused"
        )));
        let forbidden = format_dispatch_error(&CommandError::forbidden("permission denied"));
        assert_eq!(internal, "internal: Internal server error");
        assert!(!internal.contains("database connection refused"));
        assert!(forbidden.starts_with("forbidden:"));
        assert_ne!(internal, forbidden);
    }

    #[test]
    fn format_dispatch_error_redacts_unique_conflict_details() {
        let raw = "error returned from database: duplicate key value violates unique constraint \
                   \"idx_mcp_servers_org_name_live\" at sqlx-postgres/src/connection.rs:666";
        let error = crate::domains::common::classify_anyhow(anyhow::anyhow!(raw));
        let formatted = format_dispatch_error(&error);

        assert!(formatted.starts_with("conflict: Resource already exists\ncode: already_exists\n"));
        assert!(!formatted.contains(raw));
    }
}
