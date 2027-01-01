//! The mistakes a caller can make with session files, as typed errors.
//!
//! Decision: the file service names the refusal where it finds it, so the API,
//! the CLI, MCP and the workspace routes give one answer. They used to each
//! guess it from the message text, and disagreed.

use everruns_contracts::error_codes as codes;

use crate::domains::common::CommandError;

pub(crate) fn exists(message: impl Into<String>) -> anyhow::Error {
    CommandError::conflict(message)
        .with_code(&codes::FILE_ALREADY_EXISTS)
        .into()
}

pub(crate) fn not_found(message: impl Into<String>) -> anyhow::Error {
    CommandError::not_found_msg(message)
        .with_code(&codes::FILE_NOT_FOUND)
        .into()
}

pub(crate) fn read_only(message: impl Into<String>) -> anyhow::Error {
    CommandError::forbidden(message)
        .with_code(&codes::FILE_READ_ONLY)
        .into()
}

pub(crate) fn invalid_path(message: impl Into<String>) -> anyhow::Error {
    CommandError::bad_request(message)
        .with_code(&codes::INVALID_FILE_PATH)
        .into()
}

pub(crate) fn invalid_pattern(message: impl Into<String>) -> anyhow::Error {
    CommandError::bad_request(message)
        .with_code(&codes::INVALID_PATTERN)
        .into()
}

pub(crate) fn invalid_content(message: impl Into<String>) -> anyhow::Error {
    CommandError::bad_request(message).into()
}

pub(crate) fn not_empty(message: impl Into<String>) -> anyhow::Error {
    CommandError::bad_request(message)
        .with_code(&codes::DIRECTORY_NOT_EMPTY)
        .into()
}

pub(crate) fn too_large(message: impl Into<String>) -> anyhow::Error {
    CommandError::unprocessable(message)
        .with_code(&codes::FILE_TOO_LARGE)
        .into()
}

pub(crate) fn over_quota(message: impl Into<String>) -> anyhow::Error {
    CommandError::unprocessable(message)
        .with_code(&codes::STORAGE_QUOTA_EXCEEDED)
        .into()
}

pub(crate) fn changed(message: impl Into<String>) -> anyhow::Error {
    CommandError::conflict(message)
        .with_code(&codes::ENTITY_REVISION_CHANGED)
        .into()
}

/// Validate that a path is valid
pub(crate) fn validate_path(path: &str) -> anyhow::Result<()> {
    if path.is_empty() {
        return Err(invalid_path("Path cannot be empty"));
    }

    if !path.starts_with('/') {
        return Err(invalid_path("Path must start with /"));
    }

    // Check for invalid characters
    if path.contains('\0') {
        return Err(invalid_path("Path cannot contain null characters"));
    }

    // Check for .. path traversal
    if path.split('/').any(|segment| segment == "..") {
        return Err(invalid_path("Path cannot contain '..' segments"));
    }

    Ok(())
}

/// Whether the database refused a row because one with that path exists.
pub(crate) fn is_duplicate(error: &anyhow::Error) -> bool {
    let msg = error.to_string();
    msg.contains("duplicate key")
        || msg.contains("unique constraint")
        || msg.contains("UNIQUE constraint")
}
