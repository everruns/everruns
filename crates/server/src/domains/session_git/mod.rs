// Session Git domain — session-scoped git operations.

pub mod service;

pub use service::*;

/// The answer to a ref or commit this session's repository does not have.
pub(crate) fn revision_not_found(
    message: impl Into<String>,
) -> crate::domains::common::CommandError {
    crate::domains::common::CommandError::not_found_msg(message)
        .with_code(&everruns_contracts::error_codes::GIT_REVISION_NOT_FOUND)
}
