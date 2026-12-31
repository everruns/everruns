//! Every stable error code a caller can receive, with what to do about it.
//!
//! Decision: one list, and an API error can only be given a code that is on it
//! (`with_code` takes an [`ErrorCode`], not a string). A code without a next
//! step is therefore impossible to write, and the published error reference is
//! generated from the same entries, so the two cannot disagree.
//!
//! A code is a public contract: clients branch on it. Add codes freely, but
//! never rename one or give it another meaning. Add one when the caller's next
//! step differs from the general answer for the HTTP status; otherwise the
//! status codes at the top of the list are enough.

/// Where the published reference lives. Anchors are the codes themselves.
pub const ERROR_REFERENCE_URL: &str = "https://everruns.com/docs/reference/errors/";

/// What an error code belongs to, in the order the reference shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorGroup {
    /// The answer for an HTTP status when nothing more specific applies.
    General,
    /// Sign-in, tokens, membership and invitations.
    Access,
    /// Creating, changing and reading resources.
    Resources,
    /// Limits of the plan, the organization or the service.
    Limits,
    /// Models, providers and other services Everruns calls.
    Services,
    /// A run that stopped: the `error_code` on a failed message or event.
    Runs,
}

impl ErrorGroup {
    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Access => "Access and membership",
            Self::Resources => "Resources and requests",
            Self::Limits => "Limits",
            Self::Services => "Models and connected services",
            Self::Runs => "Failed runs",
        }
    }
}

/// A stable error code, what it means, and what the caller does next.
#[derive(Debug, PartialEq, Eq)]
pub struct ErrorCode {
    /// The value on the wire (snake_case).
    pub code: &'static str,
    pub group: ErrorGroup,
    /// The HTTP status it normally comes with; `None` for a code that is only
    /// seen on a run.
    pub status: Option<u16>,
    /// What happened, in one sentence.
    pub meaning: &'static str,
    /// What the caller does about it, as an instruction.
    pub next_step: &'static str,
}

impl ErrorCode {
    /// The page that explains this code.
    pub fn reference_url(&self) -> String {
        format!("{ERROR_REFERENCE_URL}#{}", self.code)
    }

    /// Whether this only restates the HTTP status. Its next step is too broad
    /// to repeat on every response.
    pub fn is_general(&self) -> bool {
        self.group == ErrorGroup::General
    }
}

/// The entry for a code received as text.
pub fn find(code: &str) -> Option<&'static ErrorCode> {
    ALL.iter().copied().find(|entry| entry.code == code)
}

/// The general code for an HTTP status.
pub fn for_status(status: u16) -> &'static ErrorCode {
    ALL.iter()
        .copied()
        .find(|entry| entry.is_general() && entry.status == Some(status))
        .unwrap_or(if status >= 500 {
            &INTERNAL_ERROR
        } else {
            &BAD_REQUEST
        })
}

macro_rules! error_codes {
    ($($name:ident = $code:literal, $group:ident, $status:expr,
        $meaning:literal, $next_step:literal;)*) => {
        $(
            #[doc = $meaning]
            pub static $name: ErrorCode = ErrorCode {
                code: $code,
                group: ErrorGroup::$group,
                status: $status,
                meaning: $meaning,
                next_step: $next_step,
            };
        )*

        /// Every code, in the order the reference lists them.
        pub static ALL: &[&ErrorCode] = &[$(&$name),*];
    };
}

error_codes! {
    // ---- General ----------------------------------------------------------
    BAD_REQUEST = "bad_request", General, Some(400),
        "The request is not valid: a field is missing, malformed or out of range.",
        "Correct what the message names and send the request again.";
    UNAUTHORIZED = "unauthorized", General, Some(401),
        "The request has no valid credential.",
        "Sign in again, or send a valid API key or personal access token.";
    FORBIDDEN = "forbidden", General, Some(403),
        "The credential is valid, but it may not do this.",
        "Ask an organization owner or admin for the permission, or use a credential that has it. Retrying gives the same answer.";
    NOT_FOUND = "not_found", General, Some(404),
        "The resource does not exist, or the credential cannot see it.",
        "Check the ID, and check that the request names the organization the resource belongs to.";
    METHOD_NOT_ALLOWED = "method_not_allowed", General, Some(405),
        "The path exists, but not for this HTTP method.",
        "Check the method in the API reference.";
    CONFLICT = "conflict", General, Some(409),
        "The request does not fit the current state of the resource.",
        "Read the resource again, resolve what the message names, then retry.";
    GONE = "gone", General, Some(410),
        "The resource existed and is no longer available.",
        "Stop using it, and create a new one if you still need it.";
    PAYLOAD_TOO_LARGE = "payload_too_large", General, Some(413),
        "The request body or the content it asks for is over the size limit.",
        "Send or request less at once.";
    UNSUPPORTED_MEDIA_TYPE = "unsupported_media_type", General, Some(415),
        "The request body has a content type this operation does not read.",
        "Set the `Content-Type` header the API reference names, usually `application/json`.";
    UNPROCESSABLE = "unprocessable", General, Some(422),
        "The request is well formed, but its content cannot be used.",
        "Correct what the message names and send the request again.";
    RATE_LIMITED = "rate_limited", General, Some(429),
        "Too many requests in a short time.",
        "Wait for the time in `retry_after_seconds` or the `Retry-After` header, then retry.";
    INTERNAL_ERROR = "internal_error", General, Some(500),
        "Everruns failed. The request was not at fault.",
        "Retry once. If it fails again, search the server logs for the `request_id`, or quote it when you report the problem.";
    NOT_IMPLEMENTED = "not_implemented", General, Some(501),
        "This server does not support the operation or is not set up for it.",
        "Ask whoever runs the server to configure what the message names.";
    BAD_GATEWAY = "bad_gateway", General, Some(502),
        "A service that Everruns called gave an answer it could not use.",
        "Retry in a moment. If it keeps failing, check the status of the service the message names.";
    SERVICE_UNAVAILABLE = "service_unavailable", General, Some(503),
        "The server cannot take the request right now.",
        "Retry after the time in `retry_after_seconds`, or in a few seconds when there is none.";
    GATEWAY_TIMEOUT = "gateway_timeout", General, Some(504),
        "A service that Everruns called did not answer in time.",
        "Retry in a moment. Check whether the first attempt took effect before you repeat a change.";

    // ---- Access -----------------------------------------------------------
    INSUFFICIENT_SCOPE = "insufficient_scope", Access, Some(403),
        "The personal access token is read-only, and the operation changes something.",
        "Use a personal access token with full access.";
    UNSUPPORTED_PAT_SCOPES = "unsupported_pat_scopes", Access, Some(400),
        "The scopes asked for a new personal access token are not supported.",
        "Omit `scopes` for full access, or pass `[\"read\"]` for a read-only token.";
    INVALID_EXPIRES_IN_DAYS = "invalid_expires_in_days", Access, Some(400),
        "The lifetime asked for a new personal access token is out of range.",
        "Send an `expires_in_days` within the range the message names.";
    PERSONAL_ACCESS_TOKEN_LIMIT_REACHED = "personal_access_token_limit_reached", Access, Some(409),
        "You already have as many personal access tokens as allowed.",
        "Revoke a token you no longer use, then create the new one.";
    INSUFFICIENT_ROLE = "insufficient_role", Access, Some(403),
        "Your role in the organization does not allow this.",
        "Ask an organization owner to do it, or to change your role.";
    INVALID_EMAIL = "invalid_email", Access, Some(400),
        "The email address is missing or malformed.",
        "Send one complete email address.";
    INVALID_ROLE = "invalid_role", Access, Some(400),
        "The role does not exist.",
        "Use `owner`, `admin` or `member`.";
    ALREADY_MEMBER = "already_member", Access, Some(409),
        "The person is already in the organization.",
        "Nothing to do. Change their role on the Members page if that was the goal.";
    MEMBER_LIMIT_REACHED = "member_limit_reached", Access, Some(409),
        "The organization has as many members as it may have.",
        "Remove a member who no longer needs access, then try again.";
    INVITE_ALREADY_PENDING = "invite_already_pending", Access, Some(409),
        "The person already has an open invitation.",
        "Resend or revoke the open invitation instead of creating another.";
    INVITE_INVALID = "invite_invalid", Access, Some(404),
        "The invitation link is not valid.",
        "Open the link from the newest invitation email, or ask for a new invitation.";
    INVITE_EMAIL_UNVERIFIED = "invite_email_unverified", Access, Some(403),
        "Your email address is not verified yet.",
        "Verify your email address, then open the invitation again.";
    INVITE_EMAIL_MISMATCH = "invite_email_mismatch", Access, Some(403),
        "The invitation was sent to another email address.",
        "Sign in with the address the invitation was sent to, or ask for an invitation to this one.";
    INVITE_REVOKED = "invite_revoked", Access, Some(409),
        "The invitation was withdrawn.",
        "Ask an organization owner or admin for a new invitation.";
    INVITE_ALREADY_ACCEPTED = "invite_already_accepted", Access, Some(409),
        "The invitation was already used.",
        "Sign in and open the organization.";
    INVITE_EXPIRED = "invite_expired", Access, Some(410),
        "The invitation is too old to use.",
        "Ask an organization owner or admin for a new invitation.";
    INVITE_NOT_ACTIONABLE = "invite_not_actionable", Access, Some(409),
        "The invitation changed while you were answering it.",
        "Reload the invitation and check its state.";
    USER_NOT_FOUND = "user_not_found", Access, Some(401),
        "The signed-in account no longer exists.",
        "Sign in again.";
    SELF_INSPECTION_DENIED = "self_inspection_denied", Access, Some(403),
        "An agent asked to read the manager notes about itself.",
        "Leave these notes to the people who manage the agent. Retrying gives the same answer.";

    // ---- Resources --------------------------------------------------------
    ALREADY_EXISTS = "already_exists", Resources, Some(409),
        "A resource with this name or key already exists.",
        "Use the existing resource, or choose another name.";
    AGENT_ID_TAKEN = "agent_id_taken", Resources, Some(409),
        "The agent ID in the request is already in use.",
        "Omit the ID so the server chooses one, or update the existing agent.";
    PROVIDER_NAME_TAKEN = "provider_name_taken", Resources, Some(409),
        "Another provider in the organization has this name.",
        "Choose another name, or update the existing provider.";
    FEATURE_NOT_ENABLED = "feature_not_enabled", Resources, Some(404),
        "The feature is turned off for the organization.",
        "Ask an organization admin to turn the feature on in Settings.";
    RESOURCE_NOT_ACTIVE = "resource_not_active", Resources, Some(400),
        "The resource is archived, deleted or turned off, so it cannot be used or changed.",
        "Restore the resource first, or choose an active one.";
    RESOURCE_IN_USE = "resource_in_use", Resources, Some(400),
        "Something else still depends on the resource.",
        "Remove or repoint what the message names, then retry.";
    BUILT_IN_RESOURCE = "built_in_resource", Resources, Some(400),
        "The resource is built in and cannot be changed.",
        "Copy it and change the copy.";
    ARCHIVE_FIRST = "archive_first", Resources, Some(400),
        "The resource is still active, and only an archived one can be deleted.",
        "Archive it, then delete it.";
    ENTITY_REVISION_CHANGED = "entity_revision_changed", Resources, Some(409),
        "The resource changed after you read it. Nothing was saved.",
        "Read the latest version, apply your change to it, and save again.";
    ENTITY_CHANGE_BUSY = "entity_change_busy", Resources, Some(409),
        "Another change to the resource is still being saved.",
        "Keep your change and retry in a few seconds.";
    FIELD_RESTORE_FAILED = "field_restore_failed", Resources, Some(409),
        "Part of an earlier version could not be restored.",
        "Open the resource, check the field the message names, and set it by hand.";
    REASON_REQUIRED = "reason_required", Resources, Some(400),
        "An agent changed something without saying why.",
        "Retry with a reason that says what the user asked for.";
    INVALID_CHANGE_REASON = "invalid_change_reason", Resources, Some(400),
        "The reason given for a change is empty, too long or not readable text.",
        "Send a short plain-text reason. In the header form it is percent-encoded UTF-8.";
    MANAGER_CONTEXT_CHANGED = "manager_context_changed", Resources, Some(409),
        "The manager notes changed after you read them.",
        "Read the notes again and retry with their current revision.";
    MANAGER_CONTEXT_TOO_LARGE = "manager_context_too_large", Resources, Some(422),
        "The manager notes would be longer than allowed.",
        "Shorten the notes, or move detail into a file or a memory.";
    IDEMPOTENCY_KEY_REUSED = "idempotency_key_reused", Resources, Some(422),
        "The `Idempotency-Key` was already used with a different request.",
        "Send a new key for a new request. Reuse a key only to repeat the same request.";
    IDEMPOTENCY_KEY_IN_PROGRESS = "idempotency_key_in_progress", Resources, Some(409),
        "The first request with this `Idempotency-Key` is still running.",
        "Wait, then repeat the request with the same key to get its result.";
    API_ENDPOINT_RETIRED = "api_endpoint_retired", Resources, Some(400),
        "The address belongs to an API that was replaced.",
        "Move to the Agent API that the response links to.";
    ATIF_CURSOR_INVALID = "atif_cursor_invalid", Resources, Some(400),
        "The cursor of a trajectory export is not valid.",
        "Start the export again without a cursor, and pass each returned cursor unchanged.";
    ATIF_EXPORT_TOO_LARGE = "atif_export_too_large", Resources, Some(413),
        "The trajectory is too large for one response.",
        "Export it in pages.";
    SESSION_TOO_LARGE_TO_EXPORT = "session_too_large_to_export", Resources, Some(422),
        "The session is too large to export in one piece.",
        "Export it in pages.";
    FILE_NOT_FOUND = "file_not_found", Resources, Some(404),
        "There is no file or folder at the path.",
        "List the parent folder to see what is there. Paths start with `/` and are case-sensitive.";
    FILE_ALREADY_EXISTS = "file_already_exists", Resources, Some(409),
        "Something already exists at the path.",
        "Update the existing file, or choose another path.";
    FILE_READ_ONLY = "file_read_only", Resources, Some(403),
        "The file or folder is read-only.",
        "Write to another path, such as a copy in `/workspace`.";
    FILE_TOO_LARGE = "file_too_large", Resources, Some(422),
        "The file is over the size limit. An upload answers 413 instead.",
        "Split the file or make it smaller.";
    INVALID_FILE_PATH = "invalid_file_path", Resources, Some(400),
        "The path cannot be used for this operation.",
        "Send a path that starts with `/`, has no `..`, and names a file or a folder as the operation needs.";
    DIRECTORY_NOT_EMPTY = "directory_not_empty", Resources, Some(400),
        "The folder still has files in it.",
        "Delete its files first, or repeat the request with `recursive=true`.";
    INVALID_PATTERN = "invalid_pattern", Resources, Some(400),
        "The search pattern is not valid or is too broad.",
        "Correct or shorten the pattern, or narrow the path it searches.";
    GIT_REVISION_NOT_FOUND = "git_revision_not_found", Resources, Some(404),
        "The branch, tag or commit does not exist in the session's repository.",
        "List the commits or branches and use one of those.";
    INVALID_SKILL_ARCHIVE = "invalid_skill_archive", Resources, Some(400),
        "The uploaded skill archive cannot be read.",
        "Upload a ZIP file with a valid `SKILL.md` at its root or in its only folder.";
    INVALID_AGENT = "invalid_agent", Resources, Some(400),
        "The agent file does not describe a valid agent.",
        "Correct the field the message names, then push the agent again.";

    // ---- Limits -----------------------------------------------------------
    MONTHLY_AGENT_LIMIT_REACHED = "monthly_agent_limit_reached", Limits, Some(409),
        "The organization created as many agents this month as it may.",
        "Change an existing agent, wait for the next month, or ask whoever runs the server to raise the limit.";
    MONTHLY_SESSION_LIMIT_REACHED = "monthly_session_limit_reached", Limits, Some(409),
        "The organization created as many sessions this month as it may.",
        "Continue in an existing session, wait for the next month, or ask whoever runs the server to raise the limit.";
    STORAGE_QUOTA_EXCEEDED = "storage_quota_exceeded", Limits, Some(422),
        "The write would take the session over its storage limit. An upload answers 413 instead.",
        "Delete files the session no longer needs, then retry.";
    AGENT_ANALYSIS_RATE_LIMITED = "agent_analysis_rate_limited", Limits, Some(429),
        "Too many agent checks in a short time.",
        "Wait for the time in `retry_after_seconds`, then run the check again.";
    AGENT_DRAFT_RATE_LIMITED = "agent_draft_rate_limited", Limits, Some(429),
        "The agent builder had too many requests in a short time.",
        "Wait for the time in `retry_after_seconds`, then ask again.";
    AGENT_HEALTH_CHECK_RATE_LIMITED = "agent_health_check_rate_limited", Limits, Some(429),
        "Too many agent health checks in a short time.",
        "Wait for the time in `retry_after_seconds`, then run the check again.";
    DATABASE_POOL_EXHAUSTED = "database_pool_exhausted", Limits, Some(503),
        "The database is at capacity for the moment.",
        "Retry after the time in `retry_after_seconds`.";
    SHARD_BUSY = "shard_busy", Limits, Some(429),
        "The part of the data plane that holds the session is short of memory.",
        "Retry after the time in the `Retry-After` header.";

    // ---- Services ---------------------------------------------------------
    PROVIDER_SYNC_FAILED = "provider_sync_failed", Services, Some(422),
        "The provider did not return its list of models.",
        "Check the provider's API key and base URL in Models, then sync again.";
    AGENT_DRAFT_FAILED = "agent_draft_failed", Services, Some(422),
        "The agent builder's model did not give a usable answer. The draft is unchanged.",
        "Send the request again, or word it more simply.";
    COST_PLAN_UNAVAILABLE = "cost_plan_unavailable", Services, Some(422),
        "There is not enough information to estimate the cost.",
        "Give the agent a model with known prices, or run it once first.";
    ORG_DECISION_MODEL_UNAVAILABLE = "org_decision_model_unavailable", Services, Some(503),
        "The organization's decision model cannot be used.",
        "Choose an enabled decision model in the organization's model settings.";
    DECISIONS_NOT_CONFIGURED = "decisions_not_configured", Services, Some(503),
        "The server has no decision service.",
        "Ask whoever runs the server to configure a decision model.";
    ENCRYPTION_NOT_CONFIGURED = "encryption_not_configured", Services, Some(503),
        "The server has no key to protect secrets with, so it cannot store or read one.",
        "Ask whoever runs the server to set `SECRETS_ENCRYPTION_KEY` and restart it.";
    DATA_PLANE_V2_UNSUPPORTED = "data_plane_v2_unsupported", Services, Some(501),
        "Agents on the data plane cannot do this yet.",
        "Leave out the feature the answer names in `feature`.";
    DATA_PLANE_UNAVAILABLE = "data_plane_unavailable", Services, Some(409),
        "The part of Everruns that runs sessions did not take the request.",
        "Retry in a few seconds.";
    SLACK_REJECTED = "slack_rejected", Services, Some(422),
        "Slack refused the change. The message has Slack's own error code.",
        "Look the code up in Slack's API documentation, or follow the manual setup steps.";
    SLACK_NOT_CONNECTED = "slack_not_connected", Services, Some(409),
        "The organization has no working Slack connection.",
        "Connect or reconnect Slack in the organization's settings, then retry.";
    SLACK_NO_ACCESS = "slack_no_access", Services, Some(409),
        "The organization's Slack connection may not manage this app.",
        "Follow the manual steps, or reconnect Slack as someone who can edit the app.";

    // ---- Runs -------------------------------------------------------------
    BUDGET_EXHAUSTED = "budget_exhausted", Runs, None,
        "The run used up its budget.",
        "Raise the budget or wait for it to reset, then send the message again.";
    BUDGET_PAUSED = "budget_paused", Runs, None,
        "The run paused at a spending limit.",
        "Continue the run in the chat, or raise the budget.";
    SOFT_LIMIT_REACHED = "soft_limit_reached", Runs, None,
        "The run reached a limit the agent sets for itself.",
        "Send another message to continue, or raise the limit in the agent's settings.";
    MAX_ITERATIONS = "max_iterations", Runs, None,
        "The run took as many steps as one run may take.",
        "Send another message to continue, or split the work into smaller tasks.";
    MODEL_NOT_CONFIGURED = "model_not_configured", Runs, None,
        "No model is set for the agent or the organization.",
        "Choose a model for the agent, or set a default model in Models.";
    MODEL_UNAVAILABLE = "model_unavailable", Runs, None,
        "The provider does not offer the model to this account.",
        "Choose another model, or check that the provider's API key has access to it.";
    MODEL_REFUSAL = "model_refusal", Runs, None,
        "The model declined the request.",
        "Rephrase the request, or choose another model.";
    REQUEST_TOO_LARGE = "request_too_large", Runs, None,
        "The conversation no longer fits the model.",
        "Start a new session, or choose a model with a larger context.";
    CONTEXT_SUMMARY_FAILED = "context_summary_failed", Runs, None,
        "The earlier conversation could not be summarized. Nothing was lost.",
        "Send the message again. If it fails again, choose another model.";
    INVALID_TOOL_SCHEMA = "invalid_tool_schema", Runs, None,
        "The provider does not accept the input schema of a connected tool.",
        "Update or disconnect the integration that has the tool, or choose another provider.";
    PROVIDER_RATE_LIMITED = "provider_rate_limited", Runs, None,
        "The model provider is limiting requests.",
        "Wait a moment and send the message again. If it happens often, raise the limit with the provider.";
    PROVIDER_USAGE_LIMIT_REACHED = "provider_usage_limit_reached", Runs, None,
        "The provider plan reached its usage limit.",
        "Wait until the plan resets, or choose a model from another provider.";
    PROVIDER_QUOTA_EXHAUSTED = "provider_quota_exhausted", Runs, None,
        "The provider account is out of credits.",
        "Add credits or raise the limit in the provider's account.";
    PROVIDER_MISCONFIGURED = "provider_misconfigured", Runs, None,
        "The provider refused the API key or its settings.",
        "Ask an administrator to check the provider's key and base URL in Models.";
    PROVIDER_ATTESTATION_REQUIRED = "provider_attestation_required", Runs, None,
        "The provider wants the account holder to confirm something first.",
        "Open the provider's settings page that the message links to and confirm it.";
    PROVIDER_UNAVAILABLE = "provider_unavailable", Runs, None,
        "The model provider is having problems.",
        "Send the message again shortly, or choose a model from another provider.";
    PROVIDER_REQUEST_REJECTED = "provider_request_rejected", Runs, None,
        "The provider did not accept the request.",
        "Choose another model, or check the model's settings. Sending the same message again does not help.";
    PROVIDER_RESPONSE_INVALID = "provider_response_invalid", Runs, None,
        "The provider's answer broke off or was empty.",
        "Send the message again. If it keeps happening, choose another model.";
    PROVIDER_SESSION_UNAVAILABLE = "provider_session_unavailable", Runs, None,
        "The provider no longer holds the session's state.",
        "Send the message again. A new provider session starts from the recent conversation.";
    DEPENDENCY_UNAVAILABLE = "dependency_unavailable", Runs, None,
        "The agent or harness that the run needs was archived or deleted.",
        "Restore it, or start a session with another agent.";
    STORAGE_UNAVAILABLE = "storage_unavailable", Runs, None,
        "The storage behind the run did not answer.",
        "Send the message again shortly. If it keeps failing, look up the reference in the server logs.";
    BLOCKED_BY_HOOK = "blocked_by_hook", Runs, None,
        "A hook on the agent rejected the message.",
        "Change the message as the hook's reason says, or change the hook.";
    PROCESSING_ERROR = "processing_error", Runs, None,
        "The run failed for a reason that is not shown here.",
        "Send the message again, unless `retryable` is false. If it fails again, look up the reference, which is the turn's ID, in the server logs or open the turn's trace.";
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fmt::Write as _;

    #[test]
    fn every_code_is_unique_and_says_what_to_do() {
        let mut seen = BTreeSet::new();
        for entry in ALL {
            assert!(seen.insert(entry.code), "{} is listed twice", entry.code);
            assert!(
                entry
                    .code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{} is not snake_case",
                entry.code
            );
            for text in [entry.meaning, entry.next_step] {
                assert!(
                    text.len() > 10 && text.ends_with('.'),
                    "{}: write a full sentence, not {text:?}",
                    entry.code
                );
            }
        }
        assert!(
            ALL.is_sorted_by_key(|entry| entry.group),
            "keep groups together"
        );
    }

    #[test]
    fn a_status_without_its_own_code_still_gets_a_general_one() {
        assert_eq!(for_status(404).code, "not_found");
        assert_eq!(for_status(418).code, "bad_request");
        assert_eq!(for_status(507).code, "internal_error");
        assert_eq!(find("insufficient_scope").unwrap().status, Some(403));
        assert!(find("no_such_code").is_none());
    }

    /// The published reference is this list. After changing a code, run
    /// `UPDATE_ERROR_REFERENCE=1 cargo test -p everruns-contracts error_reference`.
    #[test]
    fn the_error_reference_matches_the_codes() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/reference/errors.md"
        );
        let published = std::fs::read_to_string(path).expect("docs/reference/errors.md");
        const MARKER: &str = "<!-- Generated from the error codes in the source. -->\n";
        let (intro, _) = published.split_once(MARKER).expect("the generated marker");
        let mut expected = format!("{intro}{MARKER}");
        let mut group = None;
        for entry in ALL {
            if group != Some(entry.group) {
                group = Some(entry.group);
                let _ = write!(expected, "\n## {}\n", entry.group.title());
            }
            let _ = write!(expected, "\n### `{}`\n\n", entry.code);
            if let Some(status) = entry.status {
                let _ = write!(expected, "HTTP {status}. ");
            }
            let _ = write!(
                expected,
                "{}\n\n**What to do:** {}\n",
                entry.meaning, entry.next_step
            );
        }
        if std::env::var_os("UPDATE_ERROR_REFERENCE").is_some() {
            std::fs::write(path, &expected).unwrap();
            return;
        }
        assert!(
            published == expected,
            "docs/reference/errors.md is out of date; run \
             UPDATE_ERROR_REFERENCE=1 cargo test -p everruns-contracts error_reference"
        );
    }
}
