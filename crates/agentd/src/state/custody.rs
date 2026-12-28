//! A feed pointer owns its original history until immutable custody is accepted.
use super::{Change, Command, Placement, Response, SessionId, ShardState};

impl ShardState {
    pub(super) fn guard_custody(&self, command: &Command, changes: &[Change]) -> Option<Response> {
        if self.active_protocol_version() < 4 {
            return None;
        }
        if let Command::Stored { session, seg } = command
            && !self.deleted.contains(session)
            && let Some(state) = self.sessions.get(session)
            && seg.branch != state.branch
        {
            // A cancelled/old flush may finish encoding after restore reused
            // these sequence numbers. Only a byte-identical retained ref may
            // retry; it cannot attach an old branch to the new live history.
            return Some(if state.segments.contains(seg) {
                Response::Duplicate
            } else {
                Response::Rejected {
                    reason: "stored segment belongs to an earlier history branch".into(),
                }
            });
        }
        let destructive = match command {
            Command::Revert {
                session, branch, ..
            }
            | Command::ScheduleRestore {
                session, branch, ..
            } if self
                .sessions
                .get(session)
                .is_some_and(|state| state.branch == *branch) =>
            {
                None
            }
            Command::ScheduleRestore { session, .. }
            | Command::Revert { session, .. }
            | Command::Forward { session, .. }
            | Command::Drop { session, .. }
            | Command::DeleteSession { session, .. }
            | Command::Import { session, .. }
            | Command::ImportFork { session, .. } => Some(*session),
            _ => None,
        };
        if destructive.is_some_and(|session| self.pending_history(session, changes)) {
            return Some(Response::Frozen);
        }
        if let Some(session) = command.session_id()
            && self
                .sessions
                .get(&session)
                .is_some_and(|s| s.revert_pending.is_some())
            && !matches!(
                command,
                Command::ScheduleFence { .. }
                    | Command::ScheduleRestore { .. }
                    | Command::Revert { .. }
                    | Command::RevertPrepare { .. }
                    | Command::Stored { .. }
                    | Command::FilesStored { .. }
            )
        {
            return Some(Response::Frozen);
        }
        None
    }

    fn pending_history(&self, session: SessionId, changes: &[Change]) -> bool {
        // The tap runs after a whole Batch/Chain. Earlier appended events in
        // this same entry already own history even before their pointer exists.
        changes
            .iter()
            .any(|c| matches!(c, Change::Event(id, _) if *id == session))
            || self.feed.records.iter().any(|r| {
                matches!(&r.record,
                crate::dp::Record::Events { session_id, .. } if session_id == &session.to_string())
            })
    }

    pub(super) fn apply_custody(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> Response {
        match command {
            Command::FeedCustodyReady {
                incarnation,
                expected_acked,
                start,
                through,
                manifest_sha256,
            } => {
                if incarnation != self.incarnation.max(1) {
                    return Response::Rejected {
                        reason: "feed custody incarnation changed".into(),
                    };
                }
                if let Some(seal) = &self.feed.custody {
                    return if seal.start == start
                        && seal.through == through
                        && seal.manifest_sha256 == manifest_sha256
                    {
                        Response::Duplicate
                    } else {
                        Response::Frozen
                    };
                }
                if !crate::event_custody::valid_hash(&manifest_sha256)
                    || expected_acked != self.feed.acked
                    || self.feed.records.front().map(|r| (r.index, r.ordinal)) != Some(start)
                    || through < start
                    || !self
                        .feed
                        .records
                        .iter()
                        .take(crate::event_custody::BATCH_RECORDS)
                        .any(|r| (r.index, r.ordinal) == through)
                {
                    return Response::Rejected {
                        reason: "feed custody prefix changed".into(),
                    };
                }
                self.feed.custody = Some(crate::event_custody::Seal {
                    start,
                    through,
                    manifest_sha256,
                });
                Response::Ok
            }
            Command::RevertPrepare {
                session,
                incarnation,
                generation,
                current_branch,
                expected_pending,
                branch,
            } => {
                if self.incarnation.max(1) != incarnation {
                    return Response::Rejected {
                        reason: "restore source incarnation changed".into(),
                    };
                }
                let Some(state) = self.sessions.get_mut(&session) else {
                    return self.missing(session);
                };
                if state.branch == branch && state.revert_pending.is_none() {
                    return Response::Duplicate;
                }
                if state.generation != generation || state.branch != current_branch {
                    return Response::Rejected {
                        reason: "restore source placement changed".into(),
                    };
                }
                if state.revert_pending == Some(branch) {
                    return Response::Duplicate;
                }
                if state.revert_pending != expected_pending
                    || (state.revert_pending.is_none() && state.placement != Placement::Live)
                {
                    return Response::Frozen;
                }
                state.revert_pending = Some(branch);
                state.placement = Placement::Frozen;
                state.moving_to = None;
                state.authority.holder = None;
                state.authority.fence = state.authority.fence.saturating_add(1);
                changes.push(Change::Session(session));
                Response::Ok
            }
            _ => unreachable!("custody dispatch"),
        }
    }
}

impl ShardState {
    pub(crate) fn apply_revert(
        &mut self,
        session: SessionId,
        image: Box<super::SessionState>,
        branch: u64,
        now_ms: i64,
        changes: &mut Vec<Change>,
    ) -> Response {
        let checked_restore = self.active_protocol_version() >= 4;
        let index = self.last_applied.map_or(0, |l| l.index);
        let Some(state) = self.sessions.get_mut(&session) else {
            return self.missing(session);
        };
        if state.branch == branch {
            return Response::Duplicate;
        }
        let staged = state.revert_pending == Some(branch);
        if if checked_restore {
            !staged
        } else {
            state.placement != Placement::Live
        } {
            return Response::Rejected {
                reason: "restore must fence this copy and drain its feed first".into(),
            };
        }
        let mut image = *image;
        if checked_restore {
            let Some(next) = state
                .mutation_revision
                .max(image.mutation_revision)
                .checked_add(1)
            else {
                return Response::Rejected {
                    reason: "session mutation revision exhausted".into(),
                };
            };
            image.mutation_revision = next;
            image.mutable_projection = state.mutable_projection;
            image.mutable_baseline_revision = next;
        }
        image.branch = branch;
        image.generation = state.generation;
        image.tenant = state.tenant.clone();
        if checked_restore && image.tenant.is_some() {
            crate::state::mutable_recovery::suspend(&mut image, false);
        }
        let mutable = if checked_restore
            && image.mutable_projection
            && !crate::state::mutable_recovery::blocked(&image)
        {
            match crate::state::mutable_projection::snapshot(
                &image,
                session,
                image.mutation_revision,
            ) {
                Ok(records) => records,
                Err(reason) => {
                    return Response::Rejected {
                        reason: reason.into(),
                    };
                }
            }
        } else {
            Vec::new()
        };
        image.mutable_catalog_size = if image.mutable_projection {
            match crate::state::mutable_catalog::full_size(&image, session) {
                Ok(size) => Some(size),
                Err(reason) => {
                    return Response::Rejected {
                        reason: reason.into(),
                    };
                }
            }
        } else {
            None
        };
        image.authority.fence = state.authority.fence.max(image.authority.fence) + 1;
        image.authority.holder = None;
        image.placement = Placement::Live;
        image.revert_pending = None;
        image.generation = state.generation;
        image.moving_to = None;
        image.tenant = state.tenant.clone();
        image.branch = branch;
        let old = std::mem::replace(state, image);
        self.feed
            .project_session(index, &session.to_string(), state, checked_restore);
        if let Some(org) = state.tenant.as_deref() {
            for record in mutable {
                self.feed.push(index, org, now_ms, record);
                if let Some(last) = self.feed.records.back_mut() {
                    last.labels = state.labels.clone();
                }
            }
        }
        self.deleted_discard.push(old);
        changes.push(Change::Session(session));
        Response::Ok
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod stale_flush_tests {
    use super::*;
    #[test]
    fn late_old_branch_flush_cannot_attach_to_restored_history_but_retained_retry_is_safe() {
        let id = SessionId::new();
        let mut state = ShardState {
            active_protocol_version: 4,
            ..Default::default()
        };
        let old = crate::store::SegRef::legacy(1, 1, 8);
        state.sessions.insert(
            id,
            super::super::SessionState {
                branch: 9,
                ..Default::default()
            },
        );
        assert!(matches!(
            state.apply(
                Command::Stored {
                    session: id,
                    seg: old
                },
                &mut Vec::new()
            ),
            Response::Rejected { .. }
        ));
        assert!(state.sessions[&id].segments.is_empty());
        state.sessions.get_mut(&id).unwrap().segments.push(old);
        assert!(matches!(
            state.apply(
                Command::Stored {
                    session: id,
                    seg: old
                },
                &mut Vec::new()
            ),
            Response::Duplicate
        ));
        state.sessions.get_mut(&id).unwrap().segments.clear();
        state.active_protocol_version = 3;
        assert!(matches!(
            state.apply(
                Command::Stored {
                    session: id,
                    seg: old
                },
                &mut Vec::new()
            ),
            Response::Ok
        ));
        assert_eq!(state.sessions[&id].segments, vec![old]);
    }
    #[test]
    fn current_branch_flush_still_drains_during_restore_prepare_but_deleted_ids_refuse_it() {
        let id = SessionId::new();
        let mut state = ShardState {
            active_protocol_version: 4,
            ..Default::default()
        };
        state.sessions.insert(
            id,
            super::super::SessionState {
                branch: 8,
                generation: 1,
                ..Default::default()
            },
        );
        assert!(matches!(
            state.apply(
                Command::RevertPrepare {
                    session: id,
                    incarnation: 1,
                    generation: 1,
                    current_branch: 8,
                    expected_pending: None,
                    branch: 9
                },
                &mut Vec::new()
            ),
            Response::Ok
        ));
        let seg = crate::store::SegRef::legacy(1, 1, 8);
        assert!(matches!(
            state.apply(Command::Stored { session: id, seg }, &mut Vec::new()),
            Response::Ok
        ));
        assert_eq!(state.sessions[&id].segments, vec![seg]);
        state.deleted.insert(id);
        assert!(matches!(
            state.apply(Command::Stored { session: id, seg }, &mut Vec::new()),
            Response::NotFound
        ));
    }
}
