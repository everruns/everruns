//! Workspace lists out of memory (`files.rs`): storing an idle session's
//! list, loading it back for readers and before apply. Split from `sm.rs`
//! for size.

use super::*;

impl Shared {
    /// Leader only: store the workspace lists of up to `limit` sessions
    /// idle for `idle_for` whose list is not stored at its version, and
    /// return the `FilesStored` commands that record them.
    pub async fn store_file_lists(
        &self,
        limit: usize,
        idle_for: std::time::Duration,
    ) -> Vec<Command> {
        type Job = (
            SessionId,
            Option<String>,
            u64,
            BTreeMap<String, crate::files::Entry>,
        );
        let jobs: Vec<Job> = {
            let touched = self.touched.lock();
            let state = self.state.read();
            state
                .sessions
                .iter()
                .filter(|(id, s)| {
                    s.idle()
                        && s.files.wants_storing()
                        && touched.get(*id).is_none_or(|at| at.elapsed() >= idle_for)
                })
                .take(limit)
                .map(|(id, s)| {
                    (
                        *id,
                        s.tenant.clone(),
                        s.files.version,
                        s.files.entries.clone(),
                    )
                })
                .collect()
        };
        stream::iter(jobs)
            .map(|(session, owner, version, entries)| async move {
                match self
                    .store
                    .put_file_list(owner.as_deref(), session, version, &entries)
                    .await
                {
                    Ok(list) => Some(Command::FilesStored { session, list }),
                    Err(error) => {
                        tracing::debug!(%session, %error, "storing a workspace list failed");
                        None
                    }
                }
            })
            .buffer_unordered(8)
            .filter_map(|c| async move { c })
            .collect()
            .await
    }

    /// Load `session`'s workspace list back into memory if it is unloaded
    /// (`files.rs`). Readers call this before they read the entries.
    pub async fn load_files(&self, session: SessionId) -> anyhow::Result<()> {
        let list = {
            let state = self.state.read();
            match state.sessions.get(&session) {
                Some(s) if s.files.unloaded() => s.files.stored.clone(),
                _ => None,
            }
        };
        let Some(list) = list else {
            return Ok(());
        };
        let entries = self.store.get_file_list(&list).await?;
        let mut state = self.state.write();
        if let Some(s) = state.sessions.get_mut(&session) {
            let count = entries.len();
            if s.files.load(&list, entries) {
                FILES_LOADED.fetch_add(count as u64, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// Sessions whose workspace `entries` commit to, pieces of an
    /// assembled command (`Command::Part`) included.
    pub(super) fn workspace_targets(&self, entries: &[Entry]) -> Vec<SessionId> {
        fn sessions(command: &Command, out: &mut Vec<SessionId>) {
            match command {
                Command::Files { session, .. } => out.push(*session),
                Command::Batch { commands } | Command::Chain { commands } => {
                    commands.iter().for_each(|c| sessions(c, out))
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        // Assemblies as they will stand when each piece applies.
        let mut pending: HashMap<uuid::Uuid, String> = HashMap::new();
        for entry in entries {
            let EntryPayload::Normal(command) = &entry.payload else {
                continue;
            };
            match command {
                Command::Part {
                    id,
                    seq,
                    total,
                    data,
                    ..
                } => {
                    let mut text = if *seq == 0 {
                        String::new()
                    } else {
                        pending.remove(id).unwrap_or_else(|| {
                            self.state
                                .read()
                                .parts
                                .get(id)
                                .map(|a| a.data.clone())
                                .unwrap_or_default()
                        })
                    };
                    text.push_str(data);
                    if seq + 1 < *total {
                        pending.insert(*id, text);
                    } else if let Ok(whole) = serde_json::from_str::<Command>(&text) {
                        sessions(&whole, &mut out);
                    }
                }
                other => sessions(other, &mut out),
            }
        }
        let mut seen = HashSet::new();
        out.retain(|id| seen.insert(*id));
        out
    }

    /// Load the unloaded workspace lists of `sessions`, so apply never
    /// meets one. Retries the store until it answers: a replica that cannot
    /// apply a commit must not skip it. A list the store does not hold, or
    /// holds other bytes for, is a storage fault.
    #[allow(clippy::result_large_err)] // openraft's own error type
    async fn load_for_apply(&self, sessions: &[SessionId]) -> Result<(), StorageError> {
        for &session in sessions {
            let mut delay = std::time::Duration::from_millis(100);
            loop {
                match self.load_files(session).await {
                    Ok(()) => break,
                    Err(error)
                        if crate::store::is_not_found(&error)
                            || error.downcast_ref::<crate::store::ListFault>().is_some() =>
                    {
                        tracing::error!(%session, %error, "a workspace list is not loadable");
                        return Err(sm_err(io::Error::other(error.to_string())));
                    }
                    Err(error) => {
                        tracing::warn!(%session, %error, "loading a workspace list to apply a commit");
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(std::time::Duration::from_secs(5));
                    }
                }
            }
        }
        Ok(())
    }

    /// The state's write lock with the unloaded workspace lists of
    /// `targets` loaded. Unloading is a local choice that may run between
    /// the load and the lock: load again rather than apply to an empty map.
    #[allow(clippy::result_large_err)] // openraft's own error type
    pub(super) async fn lock_for_apply(
        &self,
        targets: &[SessionId],
    ) -> Result<parking_lot::RwLockWriteGuard<'_, ShardState>, StorageError> {
        loop {
            if !targets.is_empty() {
                self.load_for_apply(targets).await?;
            }
            let state = self.state.write();
            if targets
                .iter()
                .all(|id| state.sessions.get(id).is_none_or(|s| !s.files.unloaded()))
            {
                return Ok(state);
            }
        }
    }
}
