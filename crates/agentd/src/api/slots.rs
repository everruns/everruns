//! Directory slot handoff, including deletion reservations.

use super::*;

#[derive(Deserialize)]
pub(super) struct Handoff {
    to: ShardId,
}

/// `POST /shard/slots/{slot}/handoff?to=B`: hand this shard's directory
/// entries of `slot` to shard `B`. Seals the slot first, so no entry
/// changes here while it is copied; `B` keeps any entry it already has
/// (written after the seal). The directory shard then assigns the slot.
pub(super) async fn handoff_slot(
    State(node): State<Arc<Node>>,
    Path(slot): Path<u16>,
    Query(q): Query<Handoff>,
) -> Result<Json<usize>, (StatusCode, String)> {
    let error = |e: String| (StatusCode::SERVICE_UNAVAILABLE, e);
    let gateway = node
        .gateway
        .get()
        .ok_or_else(|| error("no gateway".into()))?;
    if node
        .shared
        .state
        .read()
        .directory_deleted
        .iter()
        .any(|session| crate::state::slot_of(*session) == slot)
    {
        let report: crate::inspect::ShardReport =
            gateway.call(q.to, "/shard/inspect", None).await?;
        if report.active_protocol_version < 4 {
            return Err((StatusCode::CONFLICT, "upgrade and finalize target protocol 4 before moving a directory slot with deleted ids".into()));
        }
    }
    let (_, index) = node
        .propose(Command::SealSlot { slot, to: q.to })
        .await
        .map_err(|e| error(e.to_string()))?;
    node.shared.wait_applied(index).await;
    let entries: Vec<(SessionId, crate::state::Placed)> = node
        .shared
        .state
        .read()
        .directory
        .iter()
        .filter(|(session, _)| crate::state::slot_of(**session) == slot)
        .map(|(session, placed)| (*session, *placed))
        .collect();
    let deleted: Vec<_> = node
        .shared
        .state
        .read()
        .directory_deleted
        .iter()
        .filter(|session| crate::state::slot_of(**session) == slot)
        .copied()
        .collect();
    for chunk in deleted.chunks(2000) {
        gateway
            .propose(
                q.to,
                &Command::AdoptDeleted {
                    slot,
                    sessions: chunk.to_vec(),
                },
            )
            .await
            .map_err(|(_, e)| error(e))?;
    }
    let n = entries.len();
    // At least one Adopt, so the new owner takes the slot even when empty.
    for chunk in entries
        .chunks(2000)
        .chain(entries.is_empty().then_some(&[][..]))
    {
        let command = Command::Adopt {
            slot,
            entries: chunk.to_vec(),
        };
        gateway
            .propose(q.to, &command)
            .await
            .map_err(|(_, e)| error(e))?;
    }
    Ok(Json(n))
}
