//! A node's session commands behind the Everruns `/v1` session API
//! (`gateway_v1.rs`): answering tool approvals, client-side tool results,
//! cancelling the running turn, the session's schedules, a channel's
//! prior conversation (step 11.5), and the events the control plane records
//! on a session and its storage (11.6). Each answers
//! a [`ShardReply`], so the gateway follows moves and freezes the same way
//! it does for admissions.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use everruns::hosting::SessionHosting as _;
use everruns_contracts::execution_api::{SubmitToolApprovalsRequest, ToolApprovalAnswer};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{Lookup, ShardReply, reply_of};
use crate::node::Node;
use crate::state::Placement;

type ApiError = (StatusCode, String);

/// A session opened during provider setup picks up its first configured model
/// before the first message. The live model setting keeps its definition and
/// workspace intact. Read only the published agent of this session's tenant.
pub(crate) async fn prepare_initial_model(
    node: &Node,
    id: SessionId,
    handle: &everruns::Session,
) -> Result<(), ShardReply> {
    let Lookup::Here(Some((org, agent_ref))) = crate::api::lookup(node, id, |state| {
        if !state.definition["model"].is_null()
            || !state.authority.configuration()["model"].is_null()
        {
            return None;
        }
        Some((state.tenant.clone()?, state.platform.agent_ref.clone()?))
    }) else {
        return Ok(());
    };
    let gateway = node
        .gateway
        .get()
        .ok_or_else(|| reply_of("the agent catalog is unavailable"))?;
    let definition = gateway
        .agent_revision(&org, &agent_ref)
        .await
        .map_err(|(_, error)| reply_of(error))?;
    let binding: everruns_contracts::ModelBinding =
        serde_json::from_value(definition.package["model"].clone())
            .map_err(|_| reply_of(crate::providers::MODEL_NOT_CONFIGURED))?;
    handle
        .set_model_with_defaults(
            everruns::Model::on(binding.spec.provider.as_str(), binding.spec.model),
            binding.request_defaults,
        )
        .await
        .map_err(reply_of)?;
    Ok(())
}

pub fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/sessions/{session}/approvals", post(approvals))
        .merge(permissions::router())
        .route("/shard/sessions/{session}/tool-results", post(tool_results))
        .route("/shard/sessions/{session}/cancel-turn", post(cancel_turn))
        .route("/shard/sessions/{session}/seed", post(seed))
        .route("/shard/sessions/{session}/schedules", post(schedules))
        .route("/shard/sessions/{session}/tasks", post(tasks))
        .route("/shard/sessions/{session}/task", post(task))
        .route(
            "/shard/sessions/{session}/task-state",
            post(external_tasks::call),
        )
        .route("/shard/sessions/{session}/push-configs", post(push_configs))
        .route("/shard/sessions/{session}/record", post(record))
        .route(
            "/shard/sessions/{session}/claim-approval",
            post(claim_approval),
        )
        .route(
            "/shard/sessions/{session}/storage",
            get(storage).post(change_storage),
        )
        .route(
            "/shard/sessions/{session}/storage/value",
            get(storage_value),
        )
        .route("/shard/sessions/{session}/secrets", get(secrets))
        .route("/shard/sessions/{session}/prompt-parts", get(prompt_parts))
        .route(
            "/shard/sessions/{session}/retained-state",
            get(retained_state::read).post(retained_state::retire),
        )
        .route("/shard/sessions/{session}/sender", post(sender))
        .route("/shard/sessions/{session}/activate", post(activate))
        .route("/shard/sessions/{session}/spend-hold", post(spend_hold))
        .route("/shard/sessions/{session}/model", post(set_model))
        .route("/shard/sessions/{session}/definition", post(redefine))
        .with_state(node)
}

fn parse(session: &str) -> Result<SessionId, ApiError> {
    SessionId::parse(session).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

/// The session through this node's Engine, or why not.
pub(crate) async fn resume(node: &Node, id: SessionId) -> Result<everruns::Session, ShardReply> {
    match node.engine.resume(id).await {
        Ok(handle) => Ok(handle),
        // Engine folds authority errors into `Unavailable`; ask the replica
        // why.
        Err(error) => Err(match crate::api::lookup(node, id, |s| s.placement) {
            Lookup::Moved { shard } => ShardReply::Moved { shard },
            Lookup::Missing => ShardReply::NotFound,
            Lookup::Here(Placement::Frozen | Placement::Prepared) => ShardReply::Frozen,
            Lookup::Here(_) => reply_of(error),
        }),
    }
}

async fn open_turn(node: &Node, id: SessionId) -> Result<TurnId, ShardReply> {
    match node.hosting.status(id).await {
        Ok(status) => status.open_turn.ok_or_else(|| ShardReply::Refused {
            reason: "the session is not waiting for an answer".into(),
        }),
        Err(error) => Err(reply_of(error)),
    }
}

#[derive(Deserialize)]
struct Approvals {
    command: uuid::Uuid,
    decisions: Vec<ToolApprovalAnswer>,
    /// Leave requests that are not named open.
    #[serde(default)]
    partial: bool,
    /// The answering person from the caller's verified org token, set by the
    /// gateway (never by the public body).
    #[serde(default)]
    authorizer: Option<uuid::Uuid>,
}

/// Answer the approvals the session's turn is parked on, atomically.
async fn approvals(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Approvals>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let reply = async {
        let handle = resume(&node, id).await?;
        let turn = open_turn(&node, id).await?;
        let mut request = SubmitToolApprovalsRequest {
            decisions: body.decisions,
            partial: body.partial,
        };
        permissions::spell_out(&handle, &mut request.decisions).await?;
        let response = handle
            .answer_approvals(body.command, turn, request, body.authorizer)
            .await
            .map_err(reply_of)?;
        Ok::<_, ShardReply>(ShardReply::Ok {
            value: serde_json::to_value(response).unwrap_or(Value::Null),
        })
    }
    .await;
    Ok(Json(reply.unwrap_or_else(|reply| reply)))
}

#[derive(Deserialize)]
struct ClientResult {
    tool_call_id: String,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct ToolResults {
    command: uuid::Uuid,
    tool_results: Vec<ClientResult>,
}

/// Resolve client-side tool calls the turn is parked on. The tool's name
/// comes from the pending call, never from the request.
async fn tool_results(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<ToolResults>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let accepted = body.tool_results.len();
    let reply = async {
        let handle = resume(&node, id).await?;
        let pending = handle.pending_tools().await.map_err(reply_of)?;
        let mut answers = Vec::with_capacity(accepted);
        for result in body.tool_results {
            let call = pending
                .iter()
                .find(|call| call.id == result.tool_call_id)
                .ok_or_else(|| ShardReply::Refused {
                    reason: format!("no pending tool call {}", result.tool_call_id),
                })?;
            answers.push(everruns::ToolAnswer {
                tool_call_id: result.tool_call_id,
                tool_name: call.name.clone(),
                result: result.result.unwrap_or(Value::Null),
                error: result.error,
            });
        }
        let turn = open_turn(&node, id).await?;
        handle
            .resolve_tools(body.command, turn, answers)
            .await
            .map_err(reply_of)?;
        Ok::<_, ShardReply>(ShardReply::Ok {
            value: json!({ "accepted": accepted, "status": "active" }),
        })
    }
    .await;
    Ok(Json(reply.unwrap_or_else(|reply| reply)))
}

#[derive(Deserialize)]
struct CancelTurn {
    command: uuid::Uuid,
}

/// Cancel whichever turn runs now (`POST /v1/sessions/{id}/cancel`): a
/// no-op when none does.
async fn cancel_turn(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<CancelTurn>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    // The gateway can send this to any replica. A follower must see the
    // admitted turn before deciding there is nothing to cancel.
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let input =
        match crate::api::lookup(&node, id, |s| s.authority.open.and(s.authority.open_input)) {
            Lookup::Here(input) => input,
            Lookup::Moved { shard } => return Ok(Json(ShardReply::Moved { shard })),
            Lookup::Missing => return Ok(Json(ShardReply::NotFound)),
        };
    let Some(input) = input else {
        return Ok(Json(ShardReply::Ok {
            value: json!({ "status": "no_op", "message": "No turn is running" }),
        }));
    };
    let reply = match node.hosting.cancel(id, body.command, input).await {
        Ok(()) => ShardReply::Ok {
            value: json!({ "status": "cancelled", "message": "Turn cancelled successfully" }),
        },
        Err(error) => reply_of(error),
    };
    Ok(Json(reply))
}

#[derive(Deserialize)]
struct Seed {
    /// The command's own id (retry-safe).
    command: uuid::Uuid,
    messages: Vec<everruns_core::RuntimeMessage>,
}

/// Record `messages` as the session's prior conversation, only while it has
/// none: a channel joining a thread mid-way brings what was said before.
/// `seeded` is false for a session that already holds history.
async fn seed(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Seed>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    if let Err(reply) = resume(&node, id).await {
        return Ok(Json(reply));
    }
    let reply = match node
        .hosting
        .seed_history(id, body.command, body.messages)
        .await
    {
        Ok(seeded) => ShardReply::Ok {
            value: json!({ "seeded": seeded }),
        },
        Err(error) => reply_of(error),
    };
    Ok(Json(reply))
}

#[derive(Deserialize)]
struct Redefine {
    /// The package the gateway prepared, as a create's
    /// (`gateway_dp::prepared`).
    definition: Value,
}

/// The session's agent, harness or org defaults were edited: the control
/// plane's new declaration, run from the session's next turn
/// (`Command::Redefine`). `next_turn` is false when it is the one the
/// session already runs.
async fn redefine(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Redefine>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let command = crate::state::Command::Redefine {
        session: id,
        definition: body.definition,
    };
    Ok(Json(proposed(&node, command).await?))
}

#[derive(Deserialize)]
struct SetModel {
    model: everruns_contracts::ModelBinding,
}

/// Select the model the control plane resolved after a person changed the
/// session's model (`PATCH /v1/sessions/{id}`). The session's definition is
/// fixed when it is created, so the change goes through Engine's live model
/// setting, as a model picked in the chat does: the next model call uses
/// it, and a provider the session cannot reach is refused, leaving the
/// current model in place. Selecting the same model again changes nothing.
async fn set_model(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<SetModel>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let handle = match resume(&node, id).await {
        Ok(handle) => handle,
        Err(reply) => return Ok(Json(reply)),
    };
    let binding = body.model;
    // Engine checks the provider is one the session reaches and keeps the
    // selection in the session's authority configuration, which the
    // executor running the next turn reads.
    let reply = match handle
        .set_model_with_defaults(
            everruns::Model::on(binding.spec.provider.as_str(), binding.spec.model),
            binding.request_defaults,
        )
        .await
    {
        Ok(spec) => ShardReply::Ok {
            value: json!({ "model": spec.model }),
        },
        Err(error) => reply_of(error),
    };
    Ok(Json(reply))
}

#[derive(Deserialize)]
struct Schedules {
    #[serde(default)]
    include_deleted: bool,
    /// A change to make; none lists them.
    #[serde(default)]
    action: Option<crate::platform::Op>,
}

/// List the session's schedules, or change one (`platform.rs`).
async fn schedules(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Schedules>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    // Senders are recorded only with the message (`api.rs` `send_message`).
    if matches!(body.action, Some(crate::platform::Op::Sender { .. })) {
        return Ok(Json(ShardReply::Refused {
            reason: "a sender is recorded with its message".into(),
        }));
    }
    // The session's agent is set by its create (`api.rs` `create_session`).
    if matches!(
        body.action,
        Some(crate::platform::Op::Agent { .. } | crate::platform::Op::Subagent { .. })
    ) {
        return Ok(Json(ShardReply::Refused {
            reason: "a session's agent is set when it is created".into(),
        }));
    }
    let Some(action) = body.action else {
        // Reads are linearizable (`api_files.rs`): a replica that has not
        // applied a committed delete would show the schedule after its 204.
        crate::api_files::read_barrier(&node)
            .await
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
        let listed = crate::api::lookup(&node, id, |s| {
            let live: Vec<_> = s
                .platform
                .schedules
                .values()
                .filter(|schedule| body.include_deleted || schedule.deleted_at.is_none())
                .collect();
            json!(live)
        });
        return Ok(Json(match listed {
            Lookup::Here(value) => ShardReply::Ok { value },
            Lookup::Moved { shard } => ShardReply::Moved { shard },
            Lookup::Missing => ShardReply::NotFound,
        }));
    };
    Ok(Json(platform(&node, id, action).await?))
}

/// Propose a platform change to `id`, as a [`ShardReply`].
pub(crate) async fn platform(
    node: &Node,
    id: SessionId,
    action: crate::platform::Op,
) -> Result<ShardReply, ApiError> {
    use crate::state::Command;
    let potential = matches!(&action,crate::platform::Op::CreateSchedule {schedule} if schedule.enabled)
        || matches!(&action,crate::platform::Op::UpdateSchedule {change,..} if change.enabled==Some(true) && !change.deleted);
    if potential && node.shared.state.read().active_protocol_version() >= 4 {
        let gateway = node.gateway.get().ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "schedule quota gateway is unavailable".into(),
        ))?;
        return match crate::execution::schedule_quota_client::execute(gateway, id, action).await {
            Ok(value) => Ok(ShardReply::Ok { value }),
            Err((StatusCode::LOCKED, _)) => Ok(ShardReply::Frozen),
            Err(error) => Err(error),
        };
    }
    let command = Command::Platform {
        session: id,
        action,
        now_ms: crate::node::now_ms(),
        seed: everruns_contracts::typed_id::EventId::new(),
    };
    proposed(node, command).await
}

/// Propose `command`, its outcome as a [`ShardReply`].
async fn proposed(node: &Node, command: crate::state::Command) -> Result<ShardReply, ApiError> {
    use crate::state::Response;
    Ok(match node.propose(command).await {
        Ok((Response::Value { value }, _)) => ShardReply::Ok { value },
        Ok((Response::Ok, _)) => ShardReply::Ok {
            value: serde_json::Value::Null,
        },
        Ok((Response::Moved { shard }, _)) => ShardReply::Moved { shard },
        Ok((Response::Frozen, _)) => ShardReply::Frozen,
        Ok((Response::NotFound, _)) => ShardReply::NotFound,
        Ok((Response::Rejected { reason }, _)) => ShardReply::Refused { reason },
        Ok((other, _)) => ShardReply::Refused {
            reason: format!("unexpected reply {other:?}"),
        },
        Err(error) => return Err((StatusCode::SERVICE_UNAVAILABLE, error.to_string())),
    })
}

#[derive(Deserialize)]
struct ApprovalClaim {
    expected_last_sequence: i32,
    approval_sequence: i32,
    turn_id: String,
    claim_id: String,
}

async fn claim_approval(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<ApprovalClaim>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let action = crate::platform::Op::ClaimApproval {
        expected_last_sequence: body.expected_last_sequence,
        approval_sequence: body.approval_sequence,
        turn_id: body.turn_id,
        claim_id: body.claim_id,
    };
    Ok(Json(platform(&node, id, action).await?))
}

#[derive(Deserialize)]
struct Record {
    /// The event's id, which makes a retry find it.
    event_id: everruns_contracts::typed_id::EventId,
    event: everruns_core::events::EventRequest,
}

/// Record an event the control plane produced on the session (a reaction,
/// `platform::RECORDABLE`); answers the event.
async fn record(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Record>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    // Checked again when the command applies; refused here so an event the
    // control plane may not write never enters the log.
    if let Err(reason) = crate::platform::recordable(id, &body.event) {
        return Ok(Json(ShardReply::Refused { reason }));
    }
    let action = crate::platform::Op::Record {
        event_id: body.event_id,
        request: Box::new(body.event),
    };
    Ok(Json(platform(&node, id, action).await?))
}

/// Open a moved v1 session to messages once the control plane imported it
/// (`state::Command::Importing`). Retry-safe: an open session stays open.
async fn activate(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let (response, _) = node
        .propose(crate::state::Command::Importing {
            session: id,
            on: false,
        })
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    Ok(Json(match response {
        crate::state::Response::Ok => ShardReply::Ok {
            value: json!({ "activated": true }),
        },
        crate::state::Response::Moved { shard } => ShardReply::Moved { shard },
        crate::state::Response::NotFound => ShardReply::NotFound,
        other => ShardReply::Refused {
            reason: format!("{other:?}"),
        },
    }))
}

#[derive(Deserialize)]
struct SpendHold {
    /// The control plane's budget reading for the session (status
    /// `exhausted` or `paused`); `null` releases it.
    #[serde(default)]
    hold: Option<Value>,
}

/// Hold the session's provider calls for its own budgets, or release them
/// (`allowance.rs`, `Allowances::held`).
async fn spend_hold(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<SpendHold>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let held = body.hold.is_some();
    let (response, _) = node
        .propose(crate::state::Command::SpendHold {
            session: id,
            hold: body.hold,
        })
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    Ok(Json(match response {
        crate::state::Response::Ok | crate::state::Response::Duplicate => ShardReply::Ok {
            value: json!({ "held": held }),
        },
        crate::state::Response::Moved { shard } => ShardReply::Moved { shard },
        crate::state::Response::NotFound => ShardReply::NotFound,
        other => ShardReply::Refused {
            reason: format!("{other:?}"),
        },
    }))
}

/// The session's values and secret names (`session_storage.rs`).
async fn storage(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<Lookup<Value>>, ApiError> {
    let id = parse(&session)?;
    Ok(Json(crate::api::lookup(
        &node,
        id,
        crate::session_storage::listed,
    )))
}

/// Read one value without serializing the session's entire storage map.
async fn storage_value(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Query(query): Query<StorageValueQuery>,
) -> Result<Json<Lookup<Option<String>>>, ApiError> {
    let id = parse(&session)?;
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    Ok(Json(crate::api::lookup(&node, id, |state| {
        state.authority.values.get(&query.key).cloned()
    })))
}

#[derive(Deserialize)]
struct StorageValueQuery {
    key: String,
}

/// The session's secrets as stored, sealed (`session_storage.rs`), for
/// the control plane.
async fn secrets(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<Lookup<Value>>, ApiError> {
    let id = parse(&session)?;
    Ok(Json(crate::api::lookup(
        &node,
        id,
        crate::session_storage::sealed_secrets,
    )))
}

#[derive(Deserialize)]
struct PromptPartsQuery {
    /// Comma-separated part digests.
    #[serde(default)]
    digests: String,
}

/// Stored parts of a session's model-call prompts, by digest or locator
/// (`prompt_parts.rs`), for a session this shard holds.
async fn prompt_parts(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    axum::extract::Query(query): axum::extract::Query<PromptPartsQuery>,
) -> Result<Json<Lookup<Value>>, ApiError> {
    let id = parse(&session)?;
    match crate::api::lookup(&node, id, |_| ()) {
        Lookup::Here(()) => {}
        Lookup::Moved { shard } => return Ok(Json(Lookup::Moved { shard })),
        Lookup::Missing => return Ok(Json(Lookup::Missing)),
    }
    let digests: Vec<String> = query
        .digests
        .split(',')
        .filter(|d| !d.is_empty())
        .take(100)
        .map(str::to_string)
        .collect();
    let parts = crate::prompt_parts::read(&node.shared.store, id, &digests).await;
    Ok(Json(Lookup::Here(serde_json::to_value(parts).map_err(
        |e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    )?)))
}

/// A person's change to the session's storage, through the control plane.
async fn change_storage(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(op): Json<crate::session_storage::StorageOp>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    if let Some(reason) = crate::session_storage::refused(id, &op) {
        return Ok(Json(ShardReply::Refused { reason }));
    }
    let action = crate::platform::Op::Storage(op);
    Ok(Json(platform(&node, id, action).await?))
}

#[derive(Deserialize)]
struct Tasks {
    /// One task's detail; none lists them.
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    after_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// List the session's tasks, or one with its messages (`tasks.rs`).
async fn tasks(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Tasks>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let found = crate::api::lookup(&node, id, |s| match &body.task {
        None => crate::tasks::listed(s),
        Some(task) => crate::tasks::detail(
            s,
            task,
            body.after_id.as_deref(),
            body.limit.unwrap_or(50).clamp(1, 500),
        ),
    });
    Ok(Json(match found {
        Lookup::Here(value) => ShardReply::Ok { value },
        Lookup::Moved { shard } => ShardReply::Moved { shard },
        Lookup::Missing => ShardReply::NotFound,
    }))
}

/// Cancel one of the session's tasks, or send it a person's message
/// (`tasks::api_op`); answers the task or the message, null for a task the
/// session does not have.
async fn task(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(write): Json<crate::tasks::ApiWrite>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let kind = match crate::api::lookup(&node, id, |s| crate::tasks::kind_of(s, &write.task)) {
        Lookup::Here(Some(kind)) => kind,
        Lookup::Here(None) => {
            return Ok(Json(ShardReply::Ok {
                value: serde_json::Value::Null,
            }));
        }
        Lookup::Moved { shard } => return Ok(Json(ShardReply::Moved { shard })),
        Lookup::Missing => return Ok(Json(ShardReply::NotFound)),
    };
    match crate::tasks::api_op(write, &kind) {
        Ok(op) => Ok(Json(
            platform(&node, id, crate::platform::Op::Task(op)).await?,
        )),
        Err(reason) => Ok(Json(ShardReply::Refused { reason })),
    }
}

/// A call on one task's push configs (`tasks.rs`).
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum PushConfigs {
    List {
        task: String,
    },
    Add {
        task: String,
        config: Box<crate::tasks::PushConfig>,
        /// Its signing secret, sealed with the org's data key by the edge
        /// (`gateway_v1.rs`); this node keeps only the ciphertext.
        #[serde(default)]
        sealed: Option<everruns_contracts::dataplane::SealedSecret>,
    },
    Delete {
        task: String,
        config_id: String,
    },
}

/// List, add or delete one task's push configs; null for a task the
/// session does not have. A listing never shows a secret.
async fn push_configs(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(call): Json<PushConfigs>,
) -> Result<Json<ShardReply>, ApiError> {
    use crate::tasks::TaskOp;
    let id = parse(&session)?;
    let op = match call {
        PushConfigs::List { task } => {
            // Linearizable, as schedule listings: a follower that has not
            // applied a committed add would list the task without it.
            crate::api_files::read_barrier(&node)
                .await
                .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
            let found = crate::api::lookup(&node, id, |s| {
                if !s.platform.tasks.contains_key(&task) {
                    return Value::Null;
                }
                let listed: Vec<Value> = s
                    .platform
                    .task_push_configs
                    .get(&task)
                    .into_iter()
                    .flatten()
                    .map(crate::tasks::PushConfig::public)
                    .collect();
                json!(listed)
            });
            return Ok(Json(match found {
                Lookup::Here(value) => ShardReply::Ok { value },
                Lookup::Moved { shard } => ShardReply::Moved { shard },
                Lookup::Missing => ShardReply::NotFound,
            }));
        }
        PushConfigs::Add {
            task,
            mut config,
            sealed,
        } => {
            if let Some(sealed) = sealed {
                let expected =
                    everruns_contracts::dataplane_seal::push_secret_id(&id.to_string(), &config.id);
                if sealed.secret_id != expected {
                    return Ok(Json(ShardReply::Refused {
                        reason: "the signing secret is sealed for another config".into(),
                    }));
                }
                config.has_secret = true;
                config.sealed_secret = Some(sealed);
            }
            TaskOp::AddPushConfig {
                task_id: task,
                config: *config,
            }
        }
        PushConfigs::Delete { task, config_id } => TaskOp::DeletePushConfig {
            task_id: task,
            config_id,
        },
    };
    Ok(Json(
        platform(&node, id, crate::platform::Op::Task(op)).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_core::events::{
        EventContext, EventRequest, TurnCompletedData, TurnSealedData, TurnStartedData,
    };

    #[test]
    fn authority_tracks_the_open_turn_input_through_terminal_events() {
        let session = SessionId::new();
        let (first, second) = (TurnId::new(), TurnId::new());
        let (a, b) = (MessageId::new(), MessageId::new());
        let mut state = crate::state::SessionState::default();
        let started = |turn, input| TurnStartedData {
            turn_id: turn,
            input_message_id: input,
            input_content: None,
            agent_id: None,
            agent_name: None,
            agent_description: None,
            origin: None,
        };
        state.journal(
            EventRequest::new(session, EventContext::default(), started(first, a)),
            everruns_contracts::typed_id::EventId::new(),
        );
        assert_eq!(
            state.authority.open.and(state.authority.open_input),
            Some(a)
        );
        state.journal(
            EventRequest::new(
                session,
                EventContext::default(),
                TurnCompletedData {
                    turn_id: first,
                    ..Default::default()
                },
            ),
            everruns_contracts::typed_id::EventId::new(),
        );
        assert_eq!(state.authority.open.and(state.authority.open_input), None);
        state.journal(
            EventRequest::new(session, EventContext::default(), started(second, b)),
            everruns_contracts::typed_id::EventId::new(),
        );
        assert_eq!(
            state.authority.open.and(state.authority.open_input),
            Some(b)
        );
        state.journal(
            EventRequest::new(
                session,
                EventContext::default(),
                TurnSealedData {
                    turn_id: second,
                    reason: "no_progress".into(),
                    detail: None,
                    iterations: None,
                    usage: None,
                },
            ),
            everruns_contracts::typed_id::EventId::new(),
        );
        assert_eq!(state.authority.open.and(state.authority.open_input), None);
    }
}

#[derive(Deserialize)]
struct SenderOf {
    /// `None`: the input message of the turn the session has open.
    #[serde(default)]
    message: Option<MessageId>,
}

/// Who sent the session's input message `message` (`senders.rs`), or the
/// input of the turn it has open when none is named:
/// `{"message": <id or null>, "user": <user id or null>}`. No open turn
/// names no message and no one.
async fn sender(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<SenderOf>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let found = crate::api::lookup(&node, id, |s| {
        let message = body.message.or_else(|| s.turn_input());
        let user = message.and_then(|m| s.platform.senders.of(m).map(str::to_owned));
        (message, user)
    });
    Ok(Json(match found {
        Lookup::Here((message, user)) => ShardReply::Ok {
            value: json!({ "message": message, "user": user }),
        },
        Lookup::Moved { shard } => ShardReply::Moved { shard },
        Lookup::Missing => ShardReply::NotFound,
    }))
}

mod permissions;
mod retained_state;

mod external_tasks;
