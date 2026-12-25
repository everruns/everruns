//! Fleet-authenticated generic task registry, scoped by the gateway's org.
use super::*;
use everruns_contracts::session_commands::TaskStateRequest as Request;
use everruns_core::session_task::{SessionTask, SessionTaskRegistry};
fn task(task: SessionTask) -> Value {
    let mut value = json!(task);
    value["spec"] = task.spec;
    value
}
pub(super) async fn call(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(request): Json<Request>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let registry = node.hosting.external_tasks();
    let result: everruns_contracts::error::Result<Value> = async {
        Ok(match request {
            Request::Create { input } => {
                if input.session_id != id {
                    return Err(everruns_contracts::error::AgentLoopError::config(
                        "another session's task",
                    ));
                }
                task(registry.create(input).await?)
            }
            Request::Update { task_id, update } => registry
                .update(id, &task_id, *update)
                .await?
                .map(task)
                .unwrap_or(Value::Null),
            Request::Get { task_id } => registry
                .get(id, &task_id)
                .await?
                .map(task)
                .unwrap_or(Value::Null),
            Request::List { kind, state } => Value::Array(
                registry
                    .list(
                        id,
                        Some(&everruns_core::session_task::SessionTaskFilter { kind, state }),
                    )
                    .await?
                    .into_iter()
                    .map(task)
                    .collect(),
            ),
            Request::Cancel { task_id } => registry
                .request_cancel(id, &task_id)
                .await?
                .map(task)
                .unwrap_or(Value::Null),
            Request::Message { task_id, message } => {
                json!(registry.record_message(id, &task_id, message).await?)
            }
            Request::Messages {
                task_id,
                limit,
                after_id,
            } => json!(
                registry
                    .list_messages(
                        id,
                        &task_id,
                        limit.map(|limit| limit.min(500)),
                        after_id.as_deref()
                    )
                    .await?
            ),
        })
    }
    .await;
    Ok(Json(match result {
        Ok(value) => ShardReply::Ok { value },
        Err(error) => reply_of(error),
    }))
}
