---
title: Error codes
description: Every error code Everruns returns from the API, CLI, MCP tools and failed runs, what each one means and what to do about it.
appliesTo: [platform]
---

Every error has a stable code. Branch on the code, not on the message: codes
keep their meaning, and messages can be reworded.

## Where the code appears

**API.** Errors are [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) problem
documents. `type` links to the code on this page. When there is something
specific to do, `allowed_actions` says what.

```json
{
  "type": "https://everruns.com/docs/reference/errors/#entity_revision_changed",
  "title": "Conflict",
  "status": 409,
  "detail": "The saved version changed. Your draft is kept; review the latest version before saving.",
  "code": "entity_revision_changed",
  "allowed_actions": [
    {
      "rel": "help",
      "hint": "Read the latest version, apply your change to it, and save again.",
      "href": "https://everruns.com/docs/reference/errors/#entity_revision_changed"
    }
  ],
  "request_id": "0b7e0f0c-6c1f-4e0a-9d8e-2f1f5a3c7b10"
}
```

**CLI.** The message is followed by the code in brackets and the next step.

**MCP tools.** A failed command starts with its kind, such as `conflict:`,
followed by the message. Lines with `code:`, `next:` and
`retry_after_seconds:` follow when they apply.

**Failed runs.** A message or event for a run that stopped has the code in its
`error_code` metadata.

## When to retry

- `retry_after_seconds` and the `Retry-After` header say how long to wait.
  They come with 429 responses and some 503 responses.
- Other 4xx errors give the same answer until you change something.
- For a 5xx error, retry once, then search the server logs for the
  `request_id`.

<!-- Generated from the error codes in the source. -->

## General

### `bad_request`

HTTP 400. The request is not valid: a field is missing, malformed or out of range.

**What to do:** Correct what the message names and send the request again.

### `unauthorized`

HTTP 401. The request has no valid credential.

**What to do:** Sign in again, or send a valid API key or personal access token.

### `forbidden`

HTTP 403. The credential is valid, but it may not do this.

**What to do:** Ask an organization owner or admin for the permission, or use a credential that has it. Retrying gives the same answer.

### `not_found`

HTTP 404. The resource does not exist, or the credential cannot see it.

**What to do:** Check the ID, and check that the request names the organization the resource belongs to.

### `method_not_allowed`

HTTP 405. The path exists, but not for this HTTP method.

**What to do:** Check the method in the API reference.

### `conflict`

HTTP 409. The request does not fit the current state of the resource.

**What to do:** Read the resource again, resolve what the message names, then retry.

### `gone`

HTTP 410. The resource existed and is no longer available.

**What to do:** Stop using it, and create a new one if you still need it.

### `payload_too_large`

HTTP 413. The request body or the content it asks for is over the size limit.

**What to do:** Send or request less at once.

### `unsupported_media_type`

HTTP 415. The request body has a content type this operation does not read.

**What to do:** Set the `Content-Type` header the API reference names, usually `application/json`.

### `unprocessable`

HTTP 422. The request is well formed, but its content cannot be used.

**What to do:** Correct what the message names and send the request again.

### `rate_limited`

HTTP 429. Too many requests in a short time.

**What to do:** Wait for the time in `retry_after_seconds` or the `Retry-After` header, then retry.

### `internal_error`

HTTP 500. Everruns failed. The request was not at fault.

**What to do:** Retry once. If it fails again, search the server logs for the `request_id`, or quote it when you report the problem.

### `not_implemented`

HTTP 501. This server does not support the operation or is not set up for it.

**What to do:** Ask whoever runs the server to configure what the message names.

### `bad_gateway`

HTTP 502. A service that Everruns called gave an answer it could not use.

**What to do:** Retry in a moment. If it keeps failing, check the status of the service the message names.

### `service_unavailable`

HTTP 503. The server cannot take the request right now.

**What to do:** Retry after the time in `retry_after_seconds`, or in a few seconds when there is none.

### `gateway_timeout`

HTTP 504. A service that Everruns called did not answer in time.

**What to do:** Retry in a moment. Check whether the first attempt took effect before you repeat a change.

## Access and membership

### `insufficient_scope`

HTTP 403. The personal access token is read-only, and the operation changes something.

**What to do:** Use a personal access token with full access.

### `unsupported_pat_scopes`

HTTP 400. The scopes asked for a new personal access token are not supported.

**What to do:** Omit `scopes` for full access, or pass `["read"]` for a read-only token.

### `invalid_expires_in_days`

HTTP 400. The lifetime asked for a new personal access token is out of range.

**What to do:** Send an `expires_in_days` within the range the message names.

### `personal_access_token_limit_reached`

HTTP 409. You already have as many personal access tokens as allowed.

**What to do:** Revoke a token you no longer use, then create the new one.

### `insufficient_role`

HTTP 403. Your role in the organization does not allow this.

**What to do:** Ask an organization owner to do it, or to change your role.

### `invalid_email`

HTTP 400. The email address is missing or malformed.

**What to do:** Send one complete email address.

### `invalid_role`

HTTP 400. The role does not exist.

**What to do:** Use `owner`, `admin` or `member`.

### `already_member`

HTTP 409. The person is already in the organization.

**What to do:** Nothing to do. Change their role on the Members page if that was the goal.

### `member_limit_reached`

HTTP 409. The organization has as many members as it may have.

**What to do:** Remove a member who no longer needs access, then try again.

### `invite_already_pending`

HTTP 409. The person already has an open invitation.

**What to do:** Resend or revoke the open invitation instead of creating another.

### `invite_invalid`

HTTP 404. The invitation link is not valid.

**What to do:** Open the link from the newest invitation email, or ask for a new invitation.

### `invite_email_unverified`

HTTP 403. Your email address is not verified yet.

**What to do:** Verify your email address, then open the invitation again.

### `invite_email_mismatch`

HTTP 403. The invitation was sent to another email address.

**What to do:** Sign in with the address the invitation was sent to, or ask for an invitation to this one.

### `invite_revoked`

HTTP 409. The invitation was withdrawn.

**What to do:** Ask an organization owner or admin for a new invitation.

### `invite_already_accepted`

HTTP 409. The invitation was already used.

**What to do:** Sign in and open the organization.

### `invite_expired`

HTTP 410. The invitation is too old to use.

**What to do:** Ask an organization owner or admin for a new invitation.

### `invite_not_actionable`

HTTP 409. The invitation changed while you were answering it.

**What to do:** Reload the invitation and check its state.

### `user_not_found`

HTTP 401. The signed-in account no longer exists.

**What to do:** Sign in again.

### `self_inspection_denied`

HTTP 403. An agent asked to read the manager notes about itself.

**What to do:** Leave these notes to the people who manage the agent. Retrying gives the same answer.

## Resources and requests

### `already_exists`

HTTP 409. A resource with this name or key already exists.

**What to do:** Use the existing resource, or choose another name.

### `agent_id_taken`

HTTP 409. The agent ID in the request is already in use.

**What to do:** Omit the ID so the server chooses one, or update the existing agent.

### `provider_name_taken`

HTTP 409. Another provider in the organization has this name.

**What to do:** Choose another name, or update the existing provider.

### `feature_not_enabled`

HTTP 404. The feature is turned off for the organization.

**What to do:** Ask an organization admin to turn the feature on in Settings.

### `resource_not_active`

HTTP 400. The resource is archived, deleted or turned off, so it cannot be used or changed.

**What to do:** Restore the resource first, or choose an active one.

### `resource_in_use`

HTTP 400. Something else still depends on the resource.

**What to do:** Remove or repoint what the message names, then retry.

### `built_in_resource`

HTTP 400. The resource is built in and cannot be changed.

**What to do:** Copy it and change the copy.

### `archive_first`

HTTP 400. The resource is still active, and only an archived one can be deleted.

**What to do:** Archive it, then delete it.

### `entity_revision_changed`

HTTP 409. The resource changed after you read it. Nothing was saved.

**What to do:** Read the latest version, apply your change to it, and save again.

### `entity_change_busy`

HTTP 409. Another change to the resource is still being saved.

**What to do:** Keep your change and retry in a few seconds.

### `field_restore_failed`

HTTP 409. Part of an earlier version could not be restored.

**What to do:** Open the resource, check the field the message names, and set it by hand.

### `reason_required`

HTTP 400. An agent changed something without saying why.

**What to do:** Retry with a reason that says what the user asked for.

### `invalid_change_reason`

HTTP 400. The reason given for a change is empty, too long or not readable text.

**What to do:** Send a short plain-text reason. In the header form it is percent-encoded UTF-8.

### `manager_context_changed`

HTTP 409. The manager notes changed after you read them.

**What to do:** Read the notes again and retry with their current revision.

### `manager_context_too_large`

HTTP 422. The manager notes would be longer than allowed.

**What to do:** Shorten the notes, or move detail into a file or a memory.

### `idempotency_key_reused`

HTTP 422. The `Idempotency-Key` was already used with a different request.

**What to do:** Send a new key for a new request. Reuse a key only to repeat the same request.

### `idempotency_key_in_progress`

HTTP 409. The first request with this `Idempotency-Key` is still running.

**What to do:** Wait, then repeat the request with the same key to get its result.

### `api_endpoint_retired`

HTTP 400. The address belongs to an API that was replaced.

**What to do:** Move to the Agent API that the response links to.

### `atif_cursor_invalid`

HTTP 400. The cursor of a trajectory export is not valid.

**What to do:** Start the export again without a cursor, and pass each returned cursor unchanged.

### `atif_export_too_large`

HTTP 413. The trajectory is too large for one response.

**What to do:** Export it in pages.

### `session_too_large_to_export`

HTTP 422. The session is too large to export in one piece.

**What to do:** Export it in pages.

### `file_not_found`

HTTP 404. There is no file or folder at the path.

**What to do:** List the parent folder to see what is there. Paths start with `/` and are case-sensitive.

### `file_already_exists`

HTTP 409. Something already exists at the path.

**What to do:** Update the existing file, or choose another path.

### `file_read_only`

HTTP 403. The file or folder is read-only.

**What to do:** Write to another path, such as a copy in `/workspace`.

### `file_too_large`

HTTP 422. The file is over the size limit. An upload answers 413 instead.

**What to do:** Split the file or make it smaller.

### `invalid_file_path`

HTTP 400. The path cannot be used for this operation.

**What to do:** Send a path that starts with `/`, has no `..`, and names a file or a folder as the operation needs.

### `directory_not_empty`

HTTP 400. The folder still has files in it.

**What to do:** Delete its files first, or repeat the request with `recursive=true`.

### `invalid_pattern`

HTTP 400. The search pattern is not valid or is too broad.

**What to do:** Correct or shorten the pattern, or narrow the path it searches.

### `git_revision_not_found`

HTTP 404. The branch, tag or commit does not exist in the session's repository.

**What to do:** List the commits or branches and use one of those.

### `invalid_skill_archive`

HTTP 400. The uploaded skill archive cannot be read.

**What to do:** Upload a ZIP file with a valid `SKILL.md` at its root or in its only folder.

### `invalid_agent`

HTTP 400. The agent file does not describe a valid agent.

**What to do:** Correct the field the message names, then push the agent again.

## Limits

### `monthly_agent_limit_reached`

HTTP 409. The organization created as many agents this month as it may.

**What to do:** Change an existing agent, wait for the next month, or ask whoever runs the server to raise the limit.

### `monthly_session_limit_reached`

HTTP 409. The organization created as many sessions this month as it may.

**What to do:** Continue in an existing session, wait for the next month, or ask whoever runs the server to raise the limit.

### `storage_quota_exceeded`

HTTP 422. The write would take the session over its storage limit. An upload answers 413 instead.

**What to do:** Delete files the session no longer needs, then retry.

### `agent_analysis_rate_limited`

HTTP 429. Too many agent checks in a short time.

**What to do:** Wait for the time in `retry_after_seconds`, then run the check again.

### `agent_draft_rate_limited`

HTTP 429. The agent builder had too many requests in a short time.

**What to do:** Wait for the time in `retry_after_seconds`, then ask again.

### `agent_health_check_rate_limited`

HTTP 429. Too many agent health checks in a short time.

**What to do:** Wait for the time in `retry_after_seconds`, then run the check again.

### `database_pool_exhausted`

HTTP 503. The database is at capacity for the moment.

**What to do:** Retry after the time in `retry_after_seconds`.

### `shard_busy`

HTTP 429. The part of the data plane that holds the session is short of memory.

**What to do:** Retry after the time in the `Retry-After` header.

## Models and connected services

### `provider_sync_failed`

HTTP 422. The provider did not return its list of models.

**What to do:** Check the provider's API key and base URL in Models, then sync again.

### `agent_draft_failed`

HTTP 422. The agent builder's model did not give a usable answer. The draft is unchanged.

**What to do:** Send the request again, or word it more simply.

### `cost_plan_unavailable`

HTTP 422. There is not enough information to estimate the cost.

**What to do:** Give the agent a model with known prices, or run it once first.

### `org_decision_model_unavailable`

HTTP 503. The organization's decision model cannot be used.

**What to do:** Choose an enabled decision model in the organization's model settings.

### `decisions_not_configured`

HTTP 503. The server has no decision service.

**What to do:** Ask whoever runs the server to configure a decision model.

### `encryption_not_configured`

HTTP 503. The server has no key to protect secrets with, so it cannot store or read one.

**What to do:** Ask whoever runs the server to set `SECRETS_ENCRYPTION_KEY` and restart it.

### `data_plane_v2_unsupported`

HTTP 501. Agents on the data plane cannot do this yet.

**What to do:** Leave out the feature the answer names in `feature`.

### `data_plane_unavailable`

HTTP 409. The part of Everruns that runs sessions did not take the request.

**What to do:** Retry in a few seconds.

### `slack_rejected`

HTTP 422. Slack refused the change. The message has Slack's own error code.

**What to do:** Look the code up in Slack's API documentation, or follow the manual setup steps.

### `slack_not_connected`

HTTP 409. The organization has no working Slack connection.

**What to do:** Connect or reconnect Slack in the organization's settings, then retry.

### `slack_no_access`

HTTP 409. The organization's Slack connection may not manage this app.

**What to do:** Follow the manual steps, or reconnect Slack as someone who can edit the app.

## Failed runs

### `budget_exhausted`

The run used up its budget.

**What to do:** Raise the budget or wait for it to reset, then send the message again.

### `budget_paused`

The run paused at a spending limit.

**What to do:** Continue the run in the chat, or raise the budget.

### `soft_limit_reached`

The run reached a limit the agent sets for itself.

**What to do:** Send another message to continue, or raise the limit in the agent's settings.

### `max_iterations`

The run took as many steps as one run may take.

**What to do:** Send another message to continue, or split the work into smaller tasks.

### `model_not_configured`

No model is set for the agent or the organization.

**What to do:** Choose a model for the agent, or set a default model in Models.

### `model_unavailable`

The provider does not offer the model to this account.

**What to do:** Choose another model, or check that the provider's API key has access to it.

### `model_refusal`

The model declined the request.

**What to do:** Rephrase the request, or choose another model.

### `request_too_large`

The conversation no longer fits the model.

**What to do:** Start a new session, or choose a model with a larger context.

### `context_summary_failed`

The earlier conversation could not be summarized. Nothing was lost.

**What to do:** Send the message again. If it fails again, choose another model.

### `invalid_tool_schema`

The provider does not accept the input schema of a connected tool.

**What to do:** Update or disconnect the integration that has the tool, or choose another provider.

### `provider_rate_limited`

The model provider is limiting requests.

**What to do:** Wait a moment and send the message again. If it happens often, raise the limit with the provider.

### `provider_usage_limit_reached`

The provider plan reached its usage limit.

**What to do:** Wait until the plan resets, or choose a model from another provider.

### `provider_quota_exhausted`

The provider account is out of credits.

**What to do:** Add credits or raise the limit in the provider's account.

### `provider_misconfigured`

The provider refused the API key or its settings.

**What to do:** Ask an administrator to check the provider's key and base URL in Models.

### `provider_attestation_required`

The provider wants the account holder to confirm something first.

**What to do:** Open the provider's settings page that the message links to and confirm it.

### `provider_unavailable`

The model provider is having problems.

**What to do:** Send the message again shortly, or choose a model from another provider.

### `provider_request_rejected`

The provider did not accept the request.

**What to do:** Choose another model, or check the model's settings. Sending the same message again does not help.

### `provider_response_invalid`

The provider's answer broke off or was empty.

**What to do:** Send the message again. If it keeps happening, choose another model.

### `provider_session_unavailable`

The provider no longer holds the session's state.

**What to do:** Send the message again. A new provider session starts from the recent conversation.

### `dependency_unavailable`

The agent or harness that the run needs was archived or deleted.

**What to do:** Restore it, or start a session with another agent.

### `storage_unavailable`

The storage behind the run did not answer.

**What to do:** Send the message again shortly. If it keeps failing, look up the reference in the server logs.

### `blocked_by_hook`

A hook on the agent rejected the message.

**What to do:** Change the message as the hook's reason says, or change the hook.

### `processing_error`

The run failed for a reason that is not shown here.

**What to do:** Send the message again, unless `retryable` is false. If it fails again, look up the reference, which is the turn's ID, in the server logs or open the turn's trace.
