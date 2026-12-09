//! Read-only export of opaque pre-extraction host state. This endpoint is
//! fleet-authenticated and checks the ownership ratchet after a read barrier.
use super::*;
#[derive(Deserialize)]
pub(super) struct Page {
    #[serde(default)]
    after: Option<String>,
}
pub(super) async fn read(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Query(page): Query<Page>,
) -> Result<Json<Lookup<Value>>, ApiError> {
    let id = parse(&session)?;
    if page.after.as_ref().is_some_and(|key| key.len() > 512) {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid retained-state cursor".into(),
        ));
    }
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    if node.shared.state.read().active_protocol_version < 5 {
        return Err((
            StatusCode::CONFLICT,
            "external ownership requires active protocol 5".into(),
        ));
    }
    Ok(Json(crate::api::lookup(&node, id, |state| {
        let mut bytes = 0usize;
        let mut rows = Vec::new();
        let mut next = None;
        for (key, row) in &state.platform.records.dreaming {
            if page.after.as_ref().is_some_and(|after| key <= after) {
                continue;
            }
            let size = key
                .len()
                .saturating_add(row.value.len())
                .saturating_add(256);
            if rows.len() >= 16 || bytes.saturating_add(size) > 2 * 1024 * 1024 {
                next = rows.last().map(
                    |(key, _): &(String, crate::session_records::RetainedMaintenanceRow)| {
                        key.clone()
                    },
                );
                break;
            }
            bytes += size;
            rows.push((key.clone(), row.clone()));
        }
        json!({"rows":rows,"next":next,"frozen":true})
    })))
}

#[derive(Deserialize)]
pub(super) struct Retire {
    entries: Vec<(String, i64)>,
}
pub(super) async fn retire(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(body): Json<Retire>,
) -> Result<Json<ShardReply>, ApiError> {
    let id = parse(&session)?;
    if body.entries.len() > 16 || body.entries.iter().any(|(key, _)| key.len() > 512) {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid retained-state retirement batch".into(),
        ));
    }
    platform(
        &node,
        id,
        crate::platform::Op::Records(crate::session_records::RecordOp::RetireRetained {
            entries: body.entries,
        }),
    )
    .await
    .map(Json)
}
