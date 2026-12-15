//! Session-side validation for directory-granted schedule capacity.
use crate::platform::Op;
use crate::state::{Change, Command, Placement, Response, ShardState};

impl ShardState {
    pub(super) fn apply_schedule_session(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> Response {
        let reject = |reason: &str| Response::Rejected {
            reason: reason.into(),
        };
        match command {
            Command::ScheduleFence { session, expected } => {
                let incarnation = self.incarnation;
                let Some(state) = self.sessions.get_mut(&session) else {
                    return self.missing(session);
                };
                if state.placement != Placement::Live && state.revert_pending.is_none() {
                    return Response::Frozen;
                }
                if state.importing {
                    return Response::Frozen;
                }
                if crate::schedule_quota::Context::of(state, incarnation) != expected {
                    return reject("schedule release view changed; retry");
                }
                let Some(_) = state.advance_mutation_revision() else {
                    return reject("session mutation revision exhausted");
                };
                changes.push(Change::Session(session));
                Response::Value {
                    value: serde_json::json!(crate::schedule_quota::Context::of(
                        state,
                        incarnation
                    )),
                }
            }

            Command::ScheduleAdmission {
                session,
                permit,
                action,
                now_ms,
                seed,
            } => {
                let incarnation = self.incarnation;
                let Some(state) = self.sessions.get_mut(&session) else {
                    return self.missing(session);
                };
                if state.placement != Placement::Live || state.importing {
                    return Response::Frozen;
                }
                if permit.bootstrap
                    || permit.session != session
                    || state.tenant.as_deref() != Some(&permit.org)
                {
                    return reject("schedule permit scope mismatch");
                }
                let id = match &action {
                    Op::CreateSchedule { schedule } if schedule.session_id == session => {
                        schedule.id
                    }
                    Op::UpdateSchedule { id, change }
                        if change.enabled == Some(true) && !change.deleted =>
                    {
                        *id
                    }
                    _ => return reject("invalid schedule admission action"),
                };
                if id != permit.schedule {
                    return reject("schedule permit names another schedule");
                }
                let current = crate::schedule_quota::Context::of(state, incarnation);
                // A lost create reply may retry after its own revision advance,
                // but an existing historical row is not proof that a permit
                // from another incarnation, placement or branch is still held.
                if !current.same_history(&permit.context) {
                    return reject("session history changed before schedule admission; retry");
                }
                if let Op::CreateSchedule { .. } = &action
                    && let Some(existing) = state.platform.schedules.get(&id.to_string())
                {
                    return Response::Value {
                        value: serde_json::json!(existing),
                    };
                }
                if current != permit.context {
                    return reject("session changed before schedule admission; retry");
                }
                if state.next_mutation_revision().is_none() {
                    return reject("session mutation revision exhausted");
                }
                if state.platform.active()>=everruns_contracts::runtime::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION
                    && crate::schedule_quota::increasing(&action,state) {
                    return reject("Maximum active schedules per session reached; cancel one first");
                }
                // The bounded atomic directory reserve precedes this private
                // grant command, just as spend grants precede local use.
                let recovery_due = state
                    .platform
                    .quota_reauthorization_required
                    .contains_key(&id.to_string())
                    .then(|| {
                        state
                            .platform
                            .schedules
                            .get(&id.to_string())
                            .and_then(|s| s.next_trigger_at)
                    });
                let _ = state.advance_mutation_revision();
                changes.push(Change::Session(session));
                let response = self.apply_platform(session, action, now_ms, seed, changes);
                // Reauthorization resumes the committed pending trigger. The
                // generic user enable operation normally skips missed runs.
                if matches!(&response, Response::Value { .. })
                    && let Some(Some(due)) = recovery_due
                    && let Some(schedule) = self
                        .sessions
                        .get_mut(&session)
                        .and_then(|state| state.platform.schedules.get_mut(&id.to_string()))
                    && schedule.deleted_at.is_none()
                {
                    schedule.enabled = true;
                    schedule.next_trigger_at = Some(due);
                    schedule.stop_reason = None;
                }
                response
            }
            Command::ScheduleRestore {
                session,
                image,
                branch,
                expected_revision,
                permits,
                now_ms,
            } => {
                let Some(state) = self.sessions.get(&session) else {
                    return self.missing(session);
                };
                if state.branch == branch {
                    return Response::Duplicate;
                }
                if state.mutation_revision != expected_revision {
                    return reject("restore schedule reservation became stale; retry");
                }
                let Some(org) = state.tenant.as_deref() else {
                    return reject("schedule quota restore needs an org");
                };
                if permits.len() > crate::schedule_quota::MAX_CAP {
                    return reject("too many restore schedule permits");
                }
                let mut authorized = std::collections::BTreeSet::new();
                for permit in permits {
                    if permit.org != org
                        || permit.session != session
                        || (permit.context
                            != crate::schedule_quota::Context::of(state, self.incarnation)
                            && !state
                                .platform
                                .schedules
                                .get(&permit.schedule.to_string())
                                .is_some_and(|s| s.enabled && s.deleted_at.is_none()))
                        || !authorized.insert(permit.schedule.uuid())
                    {
                        return reject("invalid restore schedule permit");
                    }
                }
                let wanted: std::collections::BTreeSet<_> = image
                    .platform
                    .schedules
                    .values()
                    .filter(|s| s.enabled && s.deleted_at.is_none())
                    .map(|s| s.id.uuid())
                    .collect();
                if wanted.len()>everruns_contracts::runtime::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION as usize {
                    return reject("restore exceeds per-session active schedule cap");
                }
                if wanted != authorized {
                    return reject("restore lacks exact active schedule quota coverage");
                }
                self.apply_revert(session, image, branch, now_ms, changes)
            }
            _ => unreachable!("schedule session dispatch"),
        }
    }
}
