//! Durable list hydration shared by normal restore and bounded off-path
//! applied-root qualification. Never initialize an unloaded workspace empty.
use super::*;
pub(crate) struct WorkspaceBudget {
    pub objects: usize,
    pub bytes: u64,
    pub max_object_bytes: u64,
}
pub(crate) async fn load_workspace_for_replay(
    store: &Store,
    state: &mut ShardState,
    entries: &[Entry],
    mut budget: Option<&mut WorkspaceBudget>,
) -> anyhow::Result<()> {
    for session in state.workspace_targets(entries) {
        let list = state
            .sessions
            .get(&session)
            .filter(|s| s.files.unloaded())
            .and_then(|s| s.files.stored.clone());
        if let Some(list) = list {
            let stored = if let Some(budget) = budget.as_deref_mut() {
                anyhow::ensure!(
                    budget.objects > 0 && budget.bytes > 0,
                    "workspace qualification budget exhausted"
                );
                budget.objects -= 1;
                let (stored, bytes) = store
                    .get_file_list_bounded(&list, budget.bytes.min(budget.max_object_bytes))
                    .await
                    .map_err(|error| {
                        let class = if error
                            .downcast_ref::<object_store::Error>()
                            .is_some_and(|e| matches!(e, object_store::Error::NotFound { .. }))
                        {
                            "workspace_missing"
                        } else if error.is::<crate::store::ListFault>() {
                            "workspace_integrity"
                        } else if error.to_string().starts_with("workspace qualification") {
                            "workspace_bound"
                        } else {
                            "workspace_transport"
                        };
                        anyhow::anyhow!("restore workspace prerequisite failed ({class})")
                    })?;
                budget.bytes = budget.bytes.checked_sub(bytes).ok_or_else(|| {
                    anyhow::anyhow!("workspace qualification byte budget exhausted")
                })?;
                stored
            } else {
                store.get_file_list(&list).await.map_err(|_| {
                    anyhow::anyhow!(
                        "restore workspace list integrity/reference verification failed"
                    )
                })?
            };
            anyhow::ensure!(
                state
                    .sessions
                    .get_mut(&session)
                    .is_some_and(|s| s.files.load(&list, stored)),
                "restore workspace prerequisite failed (workspace_state_mismatch)"
            );
        }
    }
    Ok(())
}
