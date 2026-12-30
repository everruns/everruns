// Answering a hard tool-approval request (EVE-1140).
//
// Spec: knowledge/execution/tool-approval.md.
//
// The `tool_approval` gate deferred a call it had no decision for, the engine
// parked the turn on a synthetic `approve_tool_call` call, and this endpoint
// carries what a person decided back into the run. Same pause-and-resume
// surface as `mcp_url_consent` and `question_answers`, and it follows the URL
// consent shape because the request is engine-authored:
//
//  1. The decision is recorded in session storage under the reserved
//     `tool_approval/` prefix, because the call it unlocks runs later and
//     possibly in another worker process: an "always" rule per (session, tool),
//     or a one-off answer bound to the exact call's fingerprint.
//  2. The synthetic call is completed (closing the card) and the decision goes
//     in as a user turn, which is what reaches the model, and the turn resumes.
//
// Everything that says *what* was approved — tool, fingerprint, deadline — is
// read back out of the emitted `tool.call_requested` event, never taken from
// the request body: the browser posting the decision does not get to say what
// it approved.

use std::collections::{HashMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use chrono::{DateTime, Utc};
use everruns_contracts::tool_types::{APPROVE_TOOL_CALL_TOOL, ToolApprovalRequired};
use everruns_contracts::typed_id::SessionId;
use everruns_core::Caller;
use everruns_core::events::{EventRequest, InputMessageData, ToolCompletedData};
use everruns_core::message::{ContentPart, RuntimeMessage};

use super::common::{ApiOptionExt, ApiResult, ApiResultExt, ErrorResponse};
use super::tool_results::AppState;
use crate::domains::tool_results::waiting_turn_resolution::execute_waiting_turn_resolution;
use crate::services::EventService;
use crate::storage::StorageBackend;
use crate::storage::{
    ClaimWaitingTurnResult, EventRow, WaitingTurnResolutionPlan, WaitingTurnSessionValue,
};

/// How far back to look for the request being answered. Matches the sibling
/// answer surfaces: the card is emitted by the act that just paused.
const APPROVAL_LOOKBACK_EVENTS: i32 = 200;

/// Upper bound on decisions in one submission. One act cannot gate more calls
/// than it ran, and the scheduler caps those far below this.
const MAX_DECISIONS: usize = 64;

// The wire types are the Agent Execution API's, shared with serve.
pub use everruns_contracts::execution_api::{
    SubmitToolApprovalsRequest, SubmitToolApprovalsResponse, ToolApprovalAnswer,
    ToolApprovalDecision, ToolApprovalResolution,
};

/// Routes for answering tool-approval requests. Merged into the tool-results
/// router because it is the same pause-and-resume surface.
pub fn routes() -> axum::Router<AppState> {
    axum::Router::new().route(
        "/v1/platform/sessions/{session_id}/tool-approvals",
        post(submit_tool_approvals),
    )
}

/// A pending request, recovered from the event that raised it.
#[derive(Debug, Clone)]
pub(crate) struct PendingApproval {
    /// Id of the synthetic `approve_tool_call` call.
    pub(crate) request_call_id: String,
    pub(crate) request: ToolApprovalRequired,
    pub(crate) expires_at: Option<DateTime<Utc>>,
    /// The message whose turn asks: who the agent is working for.
    pub(crate) input_message: Option<uuid::Uuid>,
}

/// Every approval request in the current `tool.call_requested` batch.
///
/// THREAT[TM-TOOL-008]: only engine-authored calls count — the name, the id
/// prefix and the payload discriminator must all match — so a model-authored
/// client tool that happens to be called `approve_tool_call` is never answered
/// as an approval.
pub(crate) fn pending_approvals_from_events(events: &[EventRow]) -> Vec<PendingApproval> {
    let Some(event) = events.last() else {
        return Vec::new();
    };
    let Some(tool_calls) = event.data.get("tool_calls").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let input_message = event
        .context
        .get("input_message_id")
        .and_then(|value| value.as_str())
        .and_then(|id| id.parse::<everruns_contracts::typed_id::MessageId>().ok())
        .map(|id| id.uuid());
    tool_calls
        .iter()
        .filter_map(|call| {
            let id = call.get("id")?.as_str()?;
            let name = call.get("name")?.as_str()?;
            let request =
                ToolApprovalRequired::from_request_call(id, name, call.get("arguments")?)?;
            let expires_at = DateTime::parse_from_rfc3339(&request.expires_at)
                .ok()
                .map(|value| value.with_timezone(&Utc));
            Some(PendingApproval {
                request_call_id: id.to_string(),
                request,
                expires_at,
                input_message,
            })
        })
        .collect()
}

/// Read the approval requests the session is currently parked on.
pub(crate) async fn pending_tool_approvals(
    db: &std::sync::Arc<StorageBackend>,
    session_id: SessionId,
) -> anyhow::Result<Vec<PendingApproval>> {
    let requested = crate::domains::sessions::events::list(
        db,
        session_id,
        None,
        None,
        &["tool.call_requested".to_string()],
        &[],
        None,
        Some(1),
    )
    .await?;
    Ok(pending_approvals_from_events(&requested))
}

pub(crate) use everruns_core::session_commands::ApprovalOutcome;
use everruns_core::session_commands::settle_permission_answer;

/// Why a resolution did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApprovalResolveError {
    /// The session is not parked on a tool call at all.
    NotWaiting(String),
    /// No pending approval request matches.
    NotFound(String),
    /// Something already answered this batch. First writer wins.
    AlreadyResolved,
    /// The request's deadline passed; the sweep owns it now.
    Expired,
    /// The submission is malformed.
    Invalid(String),
    /// Persistence or durable resume failed.
    Internal(String),
}

/// What resolving a batch writes through: storage, the event log, and the
/// durable runner that resumes the turn.
pub(crate) struct ApprovalServices<'a> {
    pub(crate) db: &'a std::sync::Arc<StorageBackend>,
    pub(crate) event_service: &'a EventService,
    pub(crate) runner: &'a std::sync::Arc<dyn everruns_core::host::TurnBackend>,
    pub(crate) credential_authorizer: Option<&'a crate::domains::common::Ctx>,
    /// The Everruns user whose answer this is, as the surface verified them.
    /// A permission is only ever allowed by somebody.
    pub(crate) approver: Option<uuid::Uuid>,
    /// The answers as they were given: how long a yes lasts, what it covers
    /// and what the agent is told with a no.
    pub(crate) answers: &'a [ToolApprovalAnswer],
    /// Leave requests that `answers` does not name open.
    pub(crate) partial: bool,
}

/// Settle every pending approval request on a parked session and resume it.
///
/// The one operation the API and the deadline sweep share, so validation,
/// recording and the single-claim resume cannot drift between them.
/// `outcomes` maps request call ids to how they end; any pending request it
/// does not name ends as `fallback`.
pub(crate) async fn resolve_tool_approvals(
    services: &ApprovalServices<'_>,
    org_id: i64,
    session_id: SessionId,
    pending: &[PendingApproval],
    outcomes: &HashMap<String, ApprovalOutcome>,
    fallback: ApprovalOutcome,
    kind: &str,
) -> Result<Vec<ToolApprovalResolution>, ApprovalResolveError> {
    let ApprovalServices {
        db,
        event_service,
        runner,
        credential_authorizer,
        approver,
        answers,
        partial,
    } = services;
    if pending.is_empty() {
        return Err(ApprovalResolveError::NotFound(
            "No pending tool approval request".to_string(),
        ));
    }
    if let Some(plane) =
        crate::domains::data_plane::session_plane::SessionPlane::of(db, org_id, session_id)
            .await
            .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?
    {
        return resolve_on_data_plane(services, &plane, pending, outcomes).await;
    }
    // One claim settles the whole batch here, so an answer cannot leave the
    // rest open the way a data plane session's can.
    if *partial
        && pending
            .iter()
            .any(|approval| !outcomes.contains_key(&approval.request_call_id))
    {
        return Err(ApprovalResolveError::Invalid(
            "This session waits for several answers: give them together".into(),
        ));
    }
    let now = Utc::now();
    // Recorded under the waiting turn, which the worker resumes; the spoken
    // decision is part of that turn, not input that starts or steers one.
    let context = crate::turns::open_turn_context(db, session_id)
        .await
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?;

    let mut session_values = Vec::new();
    let mut completions = Vec::new();
    let mut spoken = Vec::new();
    let mut resolved = Vec::new();
    for approval in pending {
        let outcome = outcomes
            .get(&approval.request_call_id)
            .copied()
            .unwrap_or(fallback);
        let request = &approval.request;
        if let Some(ticket) = request.risk.strip_prefix("credential:") {
            use everruns_contracts::execution_api::ToolApprovalDecision;
            if matches!(
                outcome,
                ApprovalOutcome::Decided(
                    ToolApprovalDecision::AllowAlways | ToolApprovalDecision::RejectAlways
                )
            ) {
                return Err(ApprovalResolveError::Invalid(
                    "Credential capture requires a decision for this exact request".into(),
                ));
            }
            if outcome.allows() {
                let authorizer = credential_authorizer.ok_or_else(|| {
                    ApprovalResolveError::Invalid(
                        "Approve credential storage from the authenticated session UI".into(),
                    )
                })?;
                let ticket = ticket.parse().map_err(|_| {
                    ApprovalResolveError::Invalid("Invalid credential request".into())
                })?;
                if request.fingerprint != request.risk || request.tool != "web_fetch" {
                    return Err(ApprovalResolveError::Invalid(
                        "Invalid credential approval".into(),
                    ));
                }
                crate::domains::credentials::service::authorize_capture_answer(
                    authorizer, session_id, ticket,
                )
                .await
                .map_err(|_| {
                    ApprovalResolveError::Invalid(
                        "You cannot authorize this credential owner or the request expired".into(),
                    )
                })?;
            }
        }
        let role_held = request
            .risk
            .starts_with(everruns_contracts::roles::ROLE_HOLD_RISK_PREFIX);
        if role_held
            && matches!(
                outcome,
                ApprovalOutcome::Decided(
                    everruns_contracts::execution_api::ToolApprovalDecision::AllowAlways
                        | everruns_contracts::execution_api::ToolApprovalDecision::RejectAlways
                )
            )
        {
            return Err(ApprovalResolveError::Invalid(
                "A call held for a role needs a decision for this exact request".into(),
            ));
        }
        let answer = answers
            .iter()
            .find(|answer| answer.tool_call_id == approval.request_call_id);
        if let (Some(_), Some(answer), Some(turn)) = (&request.permission, answer, context.turn_id)
        {
            require_approver(outcome, *approver)?;
            let (key, record, said) = settle_permission_answer(
                &approval.request_call_id,
                request,
                answer,
                *approver,
                turn,
                now,
            )
            .map_err(ApprovalResolveError::Invalid)?;
            session_values.push(WaitingTurnSessionValue {
                key,
                value: serde_json::to_string(&record)
                    .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?,
            });
            spoken.push(said);
        } else if let Some((key, mut record)) = outcome.stored_record(request, now) {
            // Who answered: the credential flow and the roles gate both check
            // the answering person when the held call runs.
            if request.risk.starts_with("credential:") || (role_held && record.allow) {
                record.authorizer_user_id = credential_authorizer.and_then(|c| c.caller.user_id);
            }
            session_values.push(WaitingTurnSessionValue {
                key,
                value: serde_json::to_string(&record)
                    .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?,
            });
            spoken.push(outcome.spoken(&request.tool));
        } else {
            spoken.push(outcome.spoken(&request.tool));
        }
        let summary = serde_json::json!({
            "outcome": outcome.label(),
            "approved": outcome.allows(),
            "tool": request.tool,
            "tool_call_id": request.tool_call_id,
        });
        completions.push(EventRequest::new(
            session_id,
            context.clone(),
            ToolCompletedData::success(
                approval.request_call_id.clone(),
                APPROVE_TOOL_CALL_TOOL.to_string(),
                vec![ContentPart::tool_result_text(&summary)],
                None,
            ),
        ));
        resolved.push(ToolApprovalResolution {
            tool_call_id: approval.request_call_id.clone(),
            tool: request.tool.clone(),
            outcome: outcome.label().to_string(),
        });
    }

    // Inherit the run's controls so the resumed turn stays on the model the
    // person was talking to (same reasoning as `mcp_url_consent`).
    let mut message = RuntimeMessage::user(spoken.join("\n"));
    message.controls = latest_user_controls(db, session_id).await;
    let mut events = vec![EventRequest::new(
        session_id,
        context,
        InputMessageData::new(message),
    )];
    events.extend(completions);

    let plan = WaitingTurnResolutionPlan {
        kind: kind.to_string(),
        events,
        session_values,
        response: serde_json::to_value(
            resolved
                .iter()
                .map(|r| (r.tool_call_id.clone(), r.outcome.clone()))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default(),
    };
    let claim = match db
        .claim_waiting_turn(org_id, session_id, plan)
        .await
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?
    {
        ClaimWaitingTurnResult::Claimed(claim) => claim,
        ClaimWaitingTurnResult::Conflict { current_status } => {
            let completed = crate::domains::sessions::events::list(
                db,
                session_id,
                None,
                None,
                &["tool.completed".to_string()],
                &[],
                None,
                Some(APPROVAL_LOOKBACK_EVENTS),
            )
            .await
            .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?;
            if completed.iter().any(|event| {
                event.data.get("tool_call_id").and_then(|v| v.as_str())
                    == Some(pending[0].request_call_id.as_str())
            }) {
                return Err(ApprovalResolveError::AlreadyResolved);
            }
            return Err(ApprovalResolveError::NotWaiting(current_status));
        }
        ClaimWaitingTurnResult::SessionNotFound => {
            return Err(ApprovalResolveError::NotFound("Session".to_string()));
        }
    };
    execute_waiting_turn_resolution(db, event_service, runner, org_id, session_id, &claim)
        .await
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?;

    // A recovered claim replays a plan another request already stored; report
    // what that plan settled rather than what this caller asked for.
    if claim.recovered
        && let Ok(stored) =
            serde_json::from_value::<Vec<(String, String)>>(claim.plan.response.clone())
    {
        for resolution in &mut resolved {
            if let Some((_, outcome)) = stored.iter().find(|(id, _)| *id == resolution.tool_call_id)
            {
                resolution.outcome = outcome.clone();
            }
        }
    }

    tracing::info!(
        session_id = %session_id,
        resolution_kind = kind,
        requests = resolved.len(),
        outcomes = ?resolved.iter().map(|r| r.outcome.as_str()).collect::<Vec<_>>(),
        "tool approval requests resolved"
    );
    Ok(resolved)
}

/// Whose answer it is on a surface without an Everruns sign-in (the agent
/// API, AG-UI): the user linked to the person the turn runs for, when the
/// answers allow a permission at all.
///
/// THREAT[TM-AGENTKEY-006]: the caller holds a channel key and says which of
/// its people is speaking. That is enough to act for them in this chat, not to
/// change what the agent may do from now on: "always" on the agent's own
/// account is for the console.
pub(crate) async fn channel_approver(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    pending: &[PendingApproval],
    answers: &[ToolApprovalAnswer],
) -> Result<Option<uuid::Uuid>, ApprovalResolveError> {
    use everruns_contracts::permissions::{PermissionAccount, PermissionScope};
    let mut approver = None;
    for answer in answers {
        let Some(approval) = pending
            .iter()
            .find(|approval| approval.request_call_id == answer.tool_call_id)
        else {
            continue;
        };
        let Some(asked) = &approval.request.permission else {
            continue;
        };
        if !ApprovalOutcome::Decided(answer.decision).allows() {
            continue;
        }
        if asked.acts_as == PermissionAccount::Agent
            && (answer.scope == Some(PermissionScope::Always)
                || answer.decision == ToolApprovalDecision::AllowAlways)
        {
            return Err(ApprovalResolveError::Invalid(
                "Allowing this from now on takes someone who can edit the agent, in the console"
                    .into(),
            ));
        }
        approver = crate::domains::permissions::worker::person_user(
            db.pool(),
            org_id,
            session,
            approval.input_message,
            &asked.approvers.people,
        )
        .await
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?;
    }
    Ok(approver)
}

/// A yes to a permission needs somebody behind it: it is recorded as theirs.
fn require_approver(
    outcome: ApprovalOutcome,
    approver: Option<uuid::Uuid>,
) -> Result<(), ApprovalResolveError> {
    if outcome.allows() && approver.is_none() {
        return Err(ApprovalResolveError::Invalid(
            "Only someone with an Everruns account in this organization can allow this. Link the \
             identity you write from to one, or answer from the console"
                .into(),
        ));
    }
    Ok(())
}

/// Answer a session whose turn is parked on its data plane: the shard owns
/// the pause, so it settles the answers and resumes.
///
/// THREAT[TM-TOOL-066]: the approver is the user this side verified, never
/// anything in the submission.
async fn resolve_on_data_plane(
    services: &ApprovalServices<'_>,
    plane: &crate::domains::data_plane::session_plane::SessionPlane,
    pending: &[PendingApproval],
    outcomes: &HashMap<String, ApprovalOutcome>,
) -> Result<Vec<ToolApprovalResolution>, ApprovalResolveError> {
    for approval in pending {
        let Some(outcome) = outcomes.get(&approval.request_call_id) else {
            continue;
        };
        if approval.request.permission.is_some() {
            require_approver(*outcome, services.approver)?;
        }
        if approval.request.risk.starts_with("credential:")
            && outcome.allows()
            && services.credential_authorizer.is_none()
        {
            return Err(ApprovalResolveError::Invalid(
                "Approve credential storage from the authenticated session UI".into(),
            ));
        }
    }
    // Keyed by the answers: a retried submission is the same command.
    let key = serde_json::to_vec(services.answers)
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))?;
    let body = serde_json::json!({
        "command": uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, &key),
        "decisions": services.answers,
        "partial": services.partial,
        "authorizer": services.approver,
    });
    let reply = plane
        .command(&everruns_contracts::session_commands::APPROVALS, &body)
        .await
        .map_err(|error| plane_refusal(&error))?;
    serde_json::from_value::<SubmitToolApprovalsResponse>(reply)
        .map(|response| response.resolved)
        .map_err(|error| ApprovalResolveError::Internal(error.to_string()))
}

/// Why the shard did not take the answers, in its own words.
fn plane_refusal(error: &anyhow::Error) -> ApprovalResolveError {
    let refused = error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_some_and(|status| status.is_client_error());
    if refused {
        ApprovalResolveError::Invalid(error.to_string())
    } else {
        ApprovalResolveError::Internal(format!("{error:#}"))
    }
}

/// Controls from the most recent user message in this session, if any.
async fn latest_user_controls(
    db: &std::sync::Arc<StorageBackend>,
    session_id: SessionId,
) -> Option<everruns_core::message::Controls> {
    let events = crate::domains::sessions::events::list(
        db,
        session_id,
        None,
        None,
        &["input.message".to_string()],
        &[],
        None,
        Some(APPROVAL_LOOKBACK_EVENTS),
    )
    .await
    .ok()?;
    events.iter().rev().find_map(|event| {
        serde_json::from_value::<everruns_core::message::Controls>(
            event.data.get("message")?.get("controls")?.clone(),
        )
        .ok()
    })
}

/// Check a submission against what is pending and turn it into outcomes.
pub(crate) fn validate_decisions(
    pending: &[PendingApproval],
    decisions: &[ToolApprovalAnswer],
    now: DateTime<Utc>,
) -> Result<HashMap<String, ApprovalOutcome>, ApprovalResolveError> {
    if decisions.is_empty() {
        return Err(ApprovalResolveError::Invalid(
            "decisions must not be empty".to_string(),
        ));
    }
    if decisions.len() > MAX_DECISIONS {
        return Err(ApprovalResolveError::Invalid(format!(
            "at most {MAX_DECISIONS} decisions per submission"
        )));
    }
    let mut seen = HashSet::new();
    let mut outcomes = HashMap::new();
    for answer in decisions {
        if !seen.insert(answer.tool_call_id.as_str()) {
            return Err(ApprovalResolveError::Invalid(format!(
                "tool call {:?} is answered more than once",
                answer.tool_call_id
            )));
        }
        let Some(approval) = pending
            .iter()
            .find(|approval| approval.request_call_id == answer.tool_call_id)
        else {
            return Err(ApprovalResolveError::NotFound(format!(
                "No pending tool approval request {:?}",
                answer.tool_call_id
            )));
        };
        // An answer after the deadline would approve a call the model has
        // already been told to treat as rejected. The sweep resolves it.
        if approval.expires_at.is_some_and(|expires| now >= expires) {
            return Err(ApprovalResolveError::Expired);
        }
        outcomes.insert(
            answer.tool_call_id.clone(),
            ApprovalOutcome::Decided(answer.decision),
        );
    }
    Ok(outcomes)
}

/// POST /v1/platform/sessions/{session_id}/tool-approvals
///
/// Records a person's decisions about tool calls an agent's `tool_approval`
/// gate held back, and resumes the paused turn.
#[utoipa::path(
    post,
    path = "/v1/platform/sessions/{session_id}/tool-approvals",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., session_...)")
    ),
    request_body = SubmitToolApprovalsRequest,
    responses(
        (status = 200, description = "Decisions recorded and turn made runnable", body = SubmitToolApprovalsResponse),
        (status = 400, description = "Invalid session ID or decisions"),
        (status = 403, description = "Caller may not manage this session"),
        (status = 404, description = "Session or pending approval request not found"),
        (status = 409, description = "Session is not waiting, the request expired, or it was already answered"),
        (status = 500, description = "Internal server error")
    ),
    tag = "sessions"
)]
pub async fn submit_tool_approvals(
    org: crate::auth::ResolvedOrg,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Json(req): Json<SubmitToolApprovalsRequest>,
) -> ApiResult<SubmitToolApprovalsResponse> {
    let session_id: SessionId = session_id.parse().map_err(|e| {
        ErrorResponse::new(format!("Invalid session ID: {}", e))
            .into_response(StatusCode::BAD_REQUEST)
    })?;

    // Approving lets a held-back action run, so it takes the same authority as
    // any other session write; attribution comes from the principal, never the
    // payload.
    let caller = Caller::from(&org);
    crate::domains::sessions::SESSION_MANAGE
        .evaluate_with(state.auth.permission_resolver.as_ref(), &caller)
        .map_err(|error| {
            ErrorResponse::new(error.to_string()).into_response(StatusCode::FORBIDDEN)
        })?;
    let session = state
        .session_service
        .get(&caller, session_id.uuid(), None)
        .await
        .log_internal_error_json("get session")?
        .ok_or_not_found_json("Session")?;
    if !crate::domains::sessions::platform_chat_owner_matches_session(&state.db, &caller, &session)
        .await
        .log_internal_error_json("authorize session owner")?
    {
        // THREAT[TM-AGENT-017]: approvals resume Platform Chat like any other
        // answer and must bind to its persisted owner too.
        return Err(ErrorResponse::not_found("Session"));
    }
    // A run's first session answers the other agents' approvals too.
    let named: Vec<&str> = req
        .decisions
        .iter()
        .map(|answer| answer.tool_call_id.as_str())
        .collect();
    let session_id =
        super::run_requests::route_answer(&state.db, org.org_id, &session, &named).await?;

    let pending = pending_tool_approvals(&state.db, session_id)
        .await
        .log_internal_error_json("read session events")?;
    let outcomes = validate_decisions(&pending, &req.decisions, Utc::now())
        .map_err(approval_error_response)?;
    let credential_ctx = crate::domains::common::Ctx::minimal(
        caller.clone(),
        state.db.clone(),
        None,
        state.auth.permission_resolver.clone(),
    );
    let resolved = resolve_tool_approvals(
        &ApprovalServices {
            db: &state.db,
            event_service: &state.event_service,
            runner: &state.runner,
            credential_authorizer: Some(&credential_ctx),
            approver: caller.user_id,
            answers: &req.decisions,
            partial: req.partial,
        },
        org.org_id,
        session_id,
        &pending,
        &outcomes,
        ApprovalOutcome::NotApproved,
        "tool_approvals",
    )
    .await
    .map_err(approval_error_response)?;

    Ok(Json(SubmitToolApprovalsResponse {
        resolved,
        status: "active".to_string(),
    }))
}

/// The HTTP answer for a resolution that did not happen. Shared by every
/// surface that serves `POST …/tool-approvals`.
pub(crate) fn approval_error_response(
    error: ApprovalResolveError,
) -> (StatusCode, Json<ErrorResponse>) {
    match error {
        ApprovalResolveError::NotWaiting(detail) => ErrorResponse::new(format!(
            "Session is not waiting for tool results (current status: {detail})"
        ))
        .into_response(StatusCode::CONFLICT),
        ApprovalResolveError::NotFound(detail) => {
            ErrorResponse::new(detail).into_response(StatusCode::NOT_FOUND)
        }
        ApprovalResolveError::AlreadyResolved => {
            ErrorResponse::new("These approval requests were already answered".to_string())
                .into_response(StatusCode::CONFLICT)
        }
        ApprovalResolveError::Expired => {
            ErrorResponse::new("The approval request expired and counts as rejected".to_string())
                .into_response(StatusCode::CONFLICT)
        }
        ApprovalResolveError::Invalid(detail) => {
            ErrorResponse::new(detail).into_response(StatusCode::BAD_REQUEST)
        }
        ApprovalResolveError::Internal(detail) => {
            tracing::error!(error = %detail, "Failed to resolve tool approvals");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::tool_approval_types::{
        always_decision_storage_key, one_off_decision_storage_key,
    };
    use serde_json::json;

    fn pending(id: &str, expires_at: &str) -> PendingApproval {
        let request: ToolApprovalRequired = serde_json::from_value(json!({
            "code": "tool_approval_required", "error": "Waiting", "tool_call_id": id,
            "tool": "send_email", "arguments": {"to": "a@example.com"},
            "fingerprint": "sha256:ab", "risk": "open_world", "mode": "normal",
            "asked_at": "2026-10-01T00:00:00Z", "expires_at": expires_at,
        }))
        .unwrap();
        PendingApproval {
            request_call_id: format!("tool_approval_{id}"),
            expires_at: DateTime::parse_from_rfc3339(expires_at)
                .ok()
                .map(|v| v.with_timezone(&Utc)),
            request,
            input_message: None,
        }
    }

    fn answer(id: &str, decision: ToolApprovalDecision) -> ToolApprovalAnswer {
        ToolApprovalAnswer::new(id.to_string(), decision)
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-10-01T00:05:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn decisions_must_name_pending_requests_once() {
        let pending = vec![pending("call_1", "2026-10-01T00:15:00Z")];
        assert!(matches!(
            validate_decisions(&pending, &[], now()),
            Err(ApprovalResolveError::Invalid(_))
        ));
        assert!(matches!(
            validate_decisions(
                &pending,
                &[answer("tool_approval_other", ToolApprovalDecision::Allow)],
                now()
            ),
            Err(ApprovalResolveError::NotFound(_))
        ));
        assert!(matches!(
            validate_decisions(
                &pending,
                &[
                    answer("tool_approval_call_1", ToolApprovalDecision::Allow),
                    answer("tool_approval_call_1", ToolApprovalDecision::Reject),
                ],
                now()
            ),
            Err(ApprovalResolveError::Invalid(_))
        ));
        let outcomes = validate_decisions(
            &pending,
            &[answer("tool_approval_call_1", ToolApprovalDecision::Allow)],
            now(),
        )
        .unwrap();
        assert_eq!(
            outcomes["tool_approval_call_1"],
            ApprovalOutcome::Decided(ToolApprovalDecision::Allow)
        );
    }

    #[test]
    fn an_expired_request_cannot_be_approved() {
        let pending = vec![pending("call_1", "2026-10-01T00:01:00Z")];
        assert_eq!(
            validate_decisions(
                &pending,
                &[answer("tool_approval_call_1", ToolApprovalDecision::Allow)],
                now()
            ),
            Err(ApprovalResolveError::Expired)
        );
    }

    #[test]
    fn only_decisions_are_recorded_and_silence_never_approves() {
        let request = pending("call_1", "2026-10-01T00:15:00Z").request;
        let (key, record) = ApprovalOutcome::Decided(ToolApprovalDecision::Allow)
            .stored_record(&request, now())
            .unwrap();
        assert_eq!(key, one_off_decision_storage_key("sha256:ab"));
        assert!(record.allow);
        assert_eq!(record.fingerprint.as_deref(), Some("sha256:ab"));

        let (key, record) = ApprovalOutcome::Decided(ToolApprovalDecision::RejectAlways)
            .stored_record(&request, now())
            .unwrap();
        assert_eq!(key, always_decision_storage_key("send_email"));
        assert!(!record.allow);
        assert!(record.fingerprint.is_none());

        assert!(
            ApprovalOutcome::NotApproved
                .stored_record(&request, now())
                .is_none()
        );
        assert!(
            ApprovalOutcome::Expired
                .stored_record(&request, now())
                .is_none()
        );
        assert!(!ApprovalOutcome::NotApproved.allows());
        assert!(!ApprovalOutcome::Expired.allows());
    }

    #[test]
    fn only_engine_authored_requests_are_pending() {
        let request = pending("call_1", "2026-10-01T00:15:00Z").request;
        let engine = request.request_call();
        let row = |calls: serde_json::Value| {
            let now = Utc::now();
            EventRow {
                id: everruns_contracts::typed_id::EventId::new(),
                session_id: SessionId::new(),
                sequence: 1,
                event_type: "tool.call_requested".to_string(),
                ts: now,
                context: json!({}),
                data: json!({ "tool_calls": calls }),
                metadata: None,
                tags: None,
                created_at: now,
            }
        };
        let found = pending_approvals_from_events(&[row(json!([engine]))]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].request.tool, "send_email");

        // Same name, model-authored id: not an approval request.
        let forged = json!([{ "id": "call_9", "name": "approve_tool_call",
            "arguments": engine.arguments }]);
        assert!(pending_approvals_from_events(&[row(forged)]).is_empty());
    }
}
