//! Deleted ids remain reserved across snapshots, moves and slot handoffs.

use super::{Change, Command, SessionId, ShardState};

impl Command {
    /// Exhaustive classification: a new session mutation must explicitly opt
    /// into the deletion fence. Nested commands are checked when applied.
    pub(crate) fn session_id(&self) -> Option<SessionId> {
        match self {
            Self::CompleteMutableRecovery { step, .. } => Some(step.authority.session),
            Self::EnableMutableProjection { session, .. }
            | Self::ScheduleAdmission { session, .. }
            | Self::ScheduleFence { session, .. }
            | Self::ScheduleRestore { session, .. }
            | Self::Host { session, .. }
            | Self::PatchSession { session, .. }
            | Self::Assign { session, .. }
            | Self::Redefine { session, .. }
            | Self::Importing { session, .. }
            | Self::Reserve { session, .. }
            | Self::SpendHold { session, .. }
            | Self::Claim { session, .. }
            | Self::Renew { session, .. }
            | Self::Progress { session, .. }
            | Self::Release { session, .. }
            | Self::AppendBatch { session, .. }
            | Self::FinishFork { session, .. }
            | Self::CopyForkCredentials { session, .. }
            | Self::Append { session, .. }
            | Self::Write { session, .. }
            | Self::Files { session, .. }
            | Self::SqlDb { session, .. }
            | Self::Platform { session, .. }
            | Self::Place { session, .. }
            | Self::Freeze { session, .. }
            | Self::Revoke { session, .. }
            | Self::RevertPrepare { session, .. }
            | Self::Revert { session, .. }
            | Self::Thaw { session, .. }
            | Self::Import { session, .. }
            | Self::ImportFork { session, .. }
            | Self::Activate { session, .. }
            | Self::Forward { session, .. }
            | Self::Drop { session, .. }
            | Self::Stored { session, .. }
            | Self::FilesStored { session, .. } => Some(*session),
            Self::ScheduleQuota { .. }
            | Self::RegisterQuotaShard { .. }
            | Self::BumpProtocol { .. }
            | Self::Batch { .. }
            | Self::Chain { .. }
            | Self::Tenant { .. }
            | Self::Locate { .. }
            | Self::Grant { .. }
            | Self::Allowance { .. }
            | Self::Config { .. }
            | Self::Admin { .. }
            | Self::Group { .. }
            | Self::Secret { .. }
            | Self::FeedCustodyReady { .. }
            | Self::FeedAcked { .. }
            | Self::Taps { .. }
            | Self::Report { .. }
            | Self::RegisterShard { .. }
            | Self::DrainShard { .. }
            | Self::RetireShard { .. }
            | Self::AssignSlot { .. }
            | Self::SealSlot { .. }
            | Self::Adopt { .. }
            | Self::DropSlot { .. }
            | Self::Part { .. }
            | Self::DeleteDirectory { .. }
            | Self::DeleteSession { .. }
            | Self::AdoptDeleted { .. }
            | Self::DeletePrepare { .. }
            | Self::DeleteHistoryPart { .. }
            | Self::DeleteScopedRecords { .. } => None,
        }
    }
}

impl ShardState {
    pub(super) fn apply_delete(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> super::Response {
        use super::Response;
        match command {
            Command::DeleteDirectory { session } => {
                // THREAT[TM-DURABLE-020]: reserve the id before any copy can
                // be removed; slot handoffs retain the same reservation.

                if let Some(to) = self.sealed.get(&super::slot_of(session)) {
                    return Response::Moved { shard: *to };
                }
                if self.directory_deleted.contains(&session) {
                    return Response::Duplicate;
                }
                if !self.directory.contains_key(&session) {
                    return Response::NotFound;
                }
                self.directory_deleted.insert(session);
                self.directory.remove(&session);
                Response::Ok
            }
            Command::DeletePrepare { session } => {
                let repeated = !self.deleted.insert(session);
                if repeated
                    && self.sessions.get(&session).is_none_or(|state| {
                        state.placement == super::Placement::Frozen
                            && state.authority.holder.is_none()
                            && state.moving_to.is_none()
                    })
                {
                    return Response::Duplicate;
                }
                if let Some(state) = self.sessions.get_mut(&session) {
                    state.placement = super::Placement::Frozen;
                    state.moving_to = None;
                    state.authority.holder = None;
                    state.authority.fence = state.authority.fence.saturating_add(1);
                    changes.push(Change::Session(session));
                }
                Response::Ok
            }
            Command::DeleteHistoryPart {
                session,
                seg,
                now_ms,
                standalone,
            } => {
                let Some(state) = self.sessions.get(&session) else {
                    return self.missing(session);
                };
                if !self.deleted.contains(&session)
                    || state.placement != super::Placement::Frozen
                    || seg.to > state.last_sequence().unwrap_or(0)
                {
                    return Response::Rejected {
                        reason: "delete history is not fenced".into(),
                    };
                }
                let through = self
                    .deleted_history
                    .get(&session)
                    .map_or(0, |history| history.through);
                if seg.to <= through {
                    return Response::Duplicate;
                }
                if seg.from != through + 1
                    || seg.to < seg.from
                    || seg.pack.is_none()
                    || seg.pack_format != 2
                    || seg.events_sha256.is_none()
                    || seg.context_sha256.is_none()
                    || seg.branch != state.branch
                {
                    return Response::Rejected {
                        reason: "noncontiguous or unchecked deleted history page".into(),
                    };
                }
                let history = self.deleted_history.entry(session).or_insert_with(|| {
                    crate::deleted_history::DeletedHistory {
                        tenant: state.tenant.clone(),
                        generation: state.generation,
                        branch: state.branch,
                        segments: Vec::new(),
                        through: 0,
                        expires_ms: standalone
                            .then(|| now_ms.saturating_add(crate::deleted_history::RETENTION_MS)),
                    }
                });
                history.segments.push(seg);
                history.through = seg.to;
                Response::Ok
            }
            Command::DeleteSession { session, now_ms } => {
                if !self.sessions.contains_key(&session) {
                    self.deleted.insert(session);
                    self.forwarded.remove(&session);
                    self.importing.remove(&session);
                    changes.push(Change::Session(session));
                    return Response::Duplicate;
                }
                if let Some(state) = self.sessions.get(&session) {
                    if !self.deleted.contains(&session)
                        || state.last_sequence().unwrap_or(0)
                            > self
                                .deleted_history
                                .get(&session)
                                .map_or(0, |history| history.through)
                    {
                        return Response::Rejected {
                            reason: "retain verified private history before deleting the authority"
                                .into(),
                        };
                    }
                }
                self.deleted.insert(session);
                if let Some(history) = self.deleted_history.get_mut(&session) {
                    if let Some(expires) = &mut history.expires_ms {
                        *expires = (*expires)
                            .max(now_ms.saturating_add(crate::deleted_history::RETENTION_MS));
                    }
                }
                if let Some(state) = self.sessions.get(&session) {
                    self.deleted_history.entry(session).or_insert_with(|| {
                        crate::deleted_history::DeletedHistory {
                            tenant: state.tenant.clone(),
                            generation: state.generation,
                            branch: state.branch,
                            segments: Vec::new(),
                            through: 0,
                            expires_ms: None,
                        }
                    });
                }
                if let Some(state) = self.sessions.remove(&session) {
                    self.allowances
                        .close_dangling(state.tenant.as_deref(), session);
                    self.deleted_discard.push(state);
                }
                self.forwarded.remove(&session);
                self.importing.remove(&session);
                changes.push(Change::Session(session));
                Response::Ok
            }
            Command::AdoptDeleted { slot, sessions } => {
                if sessions.len() > 2000
                    || sessions
                        .iter()
                        .any(|session| super::slot_of(*session) != slot)
                {
                    return Response::Rejected {
                        reason: "invalid deleted-id slot page".into(),
                    };
                }
                for session in sessions {
                    self.directory_deleted.insert(session);
                    self.directory.remove(&session);
                }
                Response::Ok
            }
            _ => unreachable!("delete commands only"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Placed, Placement, Response, SessionState, slot_of};
    use everruns::hosting::spi::session_commands::SessionCommand;
    use everruns_contracts::typed_id::EventId;

    #[test]
    fn deletion_fences_delayed_create_import_revert_and_epoch_writes_after_restart() {
        let id = SessionId::new();
        let mut shard = ShardState::default();
        shard.directory.insert(
            id,
            Placed {
                shard: 0,
                generation: 1,
            },
        );
        let image = SessionState {
            generation: 1,
            placement: Placement::Live,
            ..Default::default()
        };
        shard.sessions.insert(id, image.clone());
        let mut changes = Vec::new();
        assert!(matches!(
            shard.apply(Command::DeleteDirectory { session: id }, &mut changes),
            Response::Ok
        ));
        shard.apply(Command::DeletePrepare { session: id }, &mut changes);
        shard.apply(
            Command::DeleteSession {
                session: id,
                now_ms: 0,
            },
            &mut changes,
        );
        assert!(shard.sessions.is_empty() && shard.directory.is_empty());
        let mut shard: ShardState =
            serde_json::from_slice(&serde_json::to_vec(&shard).unwrap()).unwrap();
        let commands = [
            Command::Host {
                session: id,
                command: SessionCommand::Create {
                    binding: serde_json::json!({}),
                },
                definition: None,
                now_ms: 1,
                seed: EventId::new(),
                blobs: false,
            },
            Command::Import {
                session: id,
                image: Box::new(image.clone()),
            },
            Command::ImportFork {
                session: id,
                image: Box::new(image.clone()),
            },
            Command::Activate {
                session: id,
                generation: 1,
            },
            Command::Revert {
                session: id,
                image: Box::new(image),
                branch: 1,
                now_ms: 1,
            },
            Command::Claim {
                session: id,
                holder: "delayed".into(),
                node: 1,
                ttl_ms: 100,
                now_ms: 1,
                claim_id: None,
            },
            Command::Write {
                session: id,
                fence: 1,
                change: crate::authority::WriteOp::SetValue {
                    key: "key".into(),
                    value: "late".into(),
                },
                now_ms: 1,
            },
            Command::Place {
                session: id,
                shard: 1,
                generation: 2,
                previous: 0,
            },
            Command::AppendBatch {
                session: id,
                fence: 1,
                ordinal: 0,
                batch_id: EventId::new(),
                entries: Vec::new(),
                now_ms: 1,
                blobs: false,
            },
            Command::FinishFork {
                session: id,
                request_hash: "delayed".into(),
            },
            Command::CopyForkCredentials {
                org: "install".into(),
                session: id,
                request_hash: "delayed".into(),
                changes: Vec::new(),
            },
        ];
        for command in commands {
            assert!(matches!(
                shard.apply(command, &mut changes),
                Response::NotFound
            ));
        }
        assert!(shard.sessions.is_empty() && shard.directory.is_empty());
        assert!(matches!(
            shard.apply(Command::DeleteDirectory { session: id }, &mut changes),
            Response::Duplicate
        ));
    }

    #[test]
    fn sealed_slot_redirects_late_delete_and_adoption_keeps_the_tombstone() {
        let id = SessionId::new();
        let slot = slot_of(id);
        let entry = Placed {
            shard: 1,
            generation: 1,
        };
        let mut source = ShardState::default();
        let mut target = ShardState::default();
        let mut changes = Vec::new();
        source.directory.insert(id, entry);
        source.apply(Command::SealSlot { slot, to: 2 }, &mut changes);
        assert!(matches!(
            source.apply(Command::DeleteDirectory { session: id }, &mut changes),
            Response::Moved { shard: 2 }
        ));
        assert!(!source.directory_deleted.contains(&id));
        target.apply(
            Command::Adopt {
                slot,
                entries: vec![(id, entry)],
            },
            &mut changes,
        );
        assert!(matches!(
            target.apply(Command::DeleteDirectory { session: id }, &mut changes),
            Response::Ok
        ));
        // A delayed older placement page cannot resurrect the deleted id.
        target.apply(
            Command::Adopt {
                slot,
                entries: vec![(id, entry)],
            },
            &mut changes,
        );
        assert!(!target.directory.contains_key(&id));
        let mut next = ShardState::default();
        next.apply(
            Command::AdoptDeleted {
                slot,
                sessions: vec![id],
            },
            &mut changes,
        );
        next.apply(
            Command::Adopt {
                slot,
                entries: vec![(id, entry)],
            },
            &mut changes,
        );
        assert!(next.directory_deleted.contains(&id) && !next.directory.contains_key(&id));
        source.apply(
            Command::DeleteSession {
                session: id,
                now_ms: 0,
            },
            &mut changes,
        );
        source.apply(Command::DropSlot { slot }, &mut changes);
        assert!(!source.directory_deleted.contains(&id));
    }
    #[test]
    fn deletion_retains_only_checked_immutable_pages_and_resumes_after_restart() {
        use everruns_core::events::{Event, EventContext, InputMessageData};
        let session = SessionId::new();
        let mut events: Vec<_> = (1..=2)
            .map(|sequence| {
                let mut event = Event::new(
                    session,
                    EventContext::empty(),
                    InputMessageData::new(everruns_core::RuntimeMessage::user("private-payload")),
                );
                event.sequence = Some(sequence);
                event
            })
            .collect();
        let mut state = ShardState::default();
        state.sessions.insert(
            session,
            SessionState {
                events: events.clone(),
                tenant: Some("org-a".into()),
                generation: 2,
                ..Default::default()
            },
        );
        let mut changes = Vec::new();
        state.apply(Command::DeletePrepare { session }, &mut changes);
        let fence = state.sessions[&session].authority.fence;
        assert!(matches!(
            state.apply(Command::DeletePrepare { session }, &mut changes),
            Response::Duplicate
        ));
        assert_eq!(state.sessions[&session].authority.fence, fence);
        assert!(matches!(
            state.apply(Command::DeleteSession { session, now_ms: 1 }, &mut changes),
            Response::Rejected { .. }
        ));
        for (at, event) in events.drain(..).enumerate() {
            let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
            let seg = pack.add(&[event], 0).unwrap();
            assert!(matches!(
                state.apply(
                    Command::DeleteHistoryPart {
                        session,
                        seg,
                        now_ms: 1,
                        standalone: false
                    },
                    &mut changes
                ),
                Response::Ok
            ));
            assert!(matches!(
                state.apply(
                    Command::DeleteHistoryPart {
                        session,
                        seg,
                        now_ms: 2,
                        standalone: false
                    },
                    &mut changes
                ),
                Response::Duplicate
            ));
            assert_eq!(state.deleted_history[&session].through, at as i32 + 1);
            state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        }
        assert!(matches!(
            state.apply(Command::DeleteSession { session, now_ms: 3 }, &mut changes),
            Response::Ok
        ));
        assert!(!state.sessions.contains_key(&session));
        let retained = &state.deleted_history[&session];
        assert_eq!(retained.tenant.as_deref(), Some("org-a"));
        assert_eq!(retained.segments.len(), 2);
        assert!(
            retained.expires_ms.is_none(),
            "hosted custody never expires by transport Ack"
        );
        assert!(
            !serde_json::to_string(&state)
                .unwrap()
                .contains("private-payload"),
            "only immutable references remain in snapshots"
        );
    }
}

impl ShardState {
    pub(super) fn apply_assign(
        &mut self,
        session: SessionId,
        tenant: String,
        labels: std::collections::BTreeMap<String, String>,
        changes: &mut Vec<Change>,
    ) -> super::Response {
        let active4 = self.active_protocol_version() >= 4;
        let Some(state) = self.sessions.get_mut(&session) else {
            return self.missing(session);
        };
        match &state.tenant {
            Some(current) if *current == tenant => super::Response::Duplicate,
            Some(current) => super::Response::Rejected {
                reason: format!("session is billed to {current}"),
            },
            None => {
                state.tenant = Some(tenant);
                state.labels = labels;
                if active4 {
                    crate::mutable_recovery::bootstrap(state);
                }
                changes.push(Change::Session(session));
                super::Response::Ok
            }
        }
    }
}
