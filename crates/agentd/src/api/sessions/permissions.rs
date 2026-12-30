//! What a session's agent asks a person for, and what this session was allowed.

use super::*;
use everruns_contracts::execution_api::ToolApprovalDecision;

pub(super) fn router() -> Router<Arc<Node>> {
    Router::new()
        .route(
            "/shard/sessions/{session}/permission-requests",
            post(requests),
        )
        .route("/shard/sessions/{session}/grants", post(grants))
        .route("/shard/sessions/{session}/revoke-grant", post(revoke))
}

/// Say how long a yes to a permission request lasts when the client did not.
///
/// Decision: a voter from before permissions would keep such an answer as a
/// plain approval. Spelled out, the command carries what it needs, and
/// `Command::minimum_write_protocol` holds it back until every voter reads it.
pub(super) async fn spell_out(
    handle: &everruns::Session,
    decisions: &mut [ToolApprovalAnswer],
) -> Result<(), ShardReply> {
    let requests = handle.permission_requests().await.map_err(reply_of)?;
    for answer in decisions {
        let allows = matches!(
            answer.decision,
            ToolApprovalDecision::Allow | ToolApprovalDecision::AllowAlways
        );
        let Some(asked) = requests.iter().find(|r| r.id == answer.tool_call_id) else {
            continue;
        };
        if answer.scope.is_none() && allows {
            let chosen = everruns_core::session_commands::permission_answer(
                &asked.id,
                &asked.request,
                answer,
            )
            .map_err(|reason| ShardReply::Refused { reason })?;
            answer.scope = Some(chosen.scope);
        }
        if !allows && answer.note.is_none() {
            answer.note = Some(String::new());
        }
    }
    Ok(())
}

async fn requests(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let reply = async {
        let handle = resume(&node, id).await?;
        let data: Vec<Value> = handle
            .permission_requests()
            .await
            .map_err(reply_of)?
            .into_iter()
            .map(|asked| {
                json!({
                    "id": asked.id,
                    "turn_id": asked.turn_id,
                    "tool": asked.tool,
                    "arguments": asked.arguments,
                    "request": asked.request,
                })
            })
            .collect();
        Ok::<_, ShardReply>(ShardReply::Ok {
            value: json!({ "data": data }),
        })
    }
    .await;
    Ok(Json(reply.unwrap_or_else(|reply| reply)))
}

async fn grants(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let reply = async {
        let handle = resume(&node, id).await?;
        let grants = handle.grants().await.map_err(reply_of)?;
        Ok::<_, ShardReply>(ShardReply::Ok {
            value: json!({ "data": grants }),
        })
    }
    .await;
    Ok(Json(reply.unwrap_or_else(|reply| reply)))
}

#[derive(Deserialize)]
struct Revoke {
    command: uuid::Uuid,
    grant: String,
}

async fn revoke(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Revoke>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    let reply = async {
        let handle = resume(&node, id).await?;
        let revoked = handle
            .revoke_grant(body.command, &body.grant)
            .await
            .map_err(reply_of)?;
        Ok::<_, ShardReply>(ShardReply::Ok {
            value: json!(revoked),
        })
    }
    .await;
    Ok(Json(reply.unwrap_or_else(|reply| reply)))
}
