//! Session movement preserves causal floors across returning copies.
use super::*;
impl ShardState {
    pub(super) fn apply_movement(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> Response {
        match command {
            Command::Import { session, image } => {
                let generation = image.generation;
                let held = self.sessions.get(&session).map(|s| s.generation);
                if held == Some(generation) {
                    return Response::Duplicate;
                }
                let left = self.forwarded.get(&session).map_or(0, |l| l.generation);
                if generation <= held.unwrap_or(0).max(left) {
                    return Response::Rejected {
                        reason: format!("import at stale generation {generation}"),
                    };
                }
                if self.active_protocol_version() >= 4 {
                    let floor =
                        self.sessions
                            .get(&session)
                            .map(|s| (s.mutation_revision, s.mutable_projection, Some(s.branch)))
                            .into_iter()
                            .chain(self.forwarded.get(&session).map(|s| {
                                (s.mutation_revision, s.mutable_projection, s.history_branch)
                            }))
                            .fold((0, false), |old, (revision, enabled, branch)| {
                                (
                                    if branch.is_none() || branch == Some(image.branch) {
                                        old.0.max(revision)
                                    } else {
                                        old.0
                                    },
                                    old.1 || enabled,
                                )
                            });
                    let changed_epoch =
                        self.sessions.get(&session).is_some_and(|old| {
                            old.mutable_projection && old.branch != image.branch
                        }) || self.forwarded.get(&session).is_some_and(|old| {
                            old.mutable_projection
                                && old
                                    .history_branch
                                    .is_none_or(|branch| branch != image.branch)
                        });
                    if changed_epoch
                        && crate::state::mutable_recovery::marker(&image).is_none_or(|marker| {
                            marker.branch != image.branch
                                || !marker.pending && marker.request.is_none()
                        })
                    {
                        return Response::Rejected {
                            reason: "imported new mutable branch lacks its durable recovery fence"
                                .into(),
                        };
                    }
                    if image.mutation_revision < floor.0 || (floor.1 && !image.mutable_projection) {
                        return Response::Rejected {
                            reason: "import would rewind causal mutation authority".into(),
                        };
                    }
                }
                let size = if image.mutable_projection {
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
                self.forwarded.remove(&session);
                let mut image = *image;
                image.mutable_catalog_size = size;
                if self.active_protocol_version() >= 4 {
                    crate::state::mutable_recovery::bootstrap(&mut image);
                }
                image.placement = Placement::Prepared;
                image.moving_to = None;
                if let Some(old) = self.sessions.insert(session, image) {
                    self.deleted_discard.push(old);
                }
                changes.push(Change::Session(session));
                Response::Ok
            }
            Command::Activate {
                session,
                generation,
            } => {
                let Some(state) = self.session_mut(session) else {
                    return self.missing(session);
                };
                match (state.placement, state.generation == generation) {
                    (Placement::Prepared, true) => {
                        state.placement = Placement::Live;
                        changes.push(Change::Session(session));
                        Response::Ok
                    }
                    // Already activated, and possibly leaving again since.
                    (_, true) => Response::Duplicate,
                    _ => Response::Rejected {
                        reason: format!("no prepared copy at generation {generation}"),
                    },
                }
            }
            Command::Forward {
                session,
                shard,
                generation,
            } => {
                match self.sessions.get(&session) {
                    Some(s)
                        if s.placement == Placement::Frozen && s.generation + 1 == generation => {}
                    Some(_) => {
                        return Response::Rejected {
                            reason: format!("no leaving copy for generation {generation}"),
                        };
                    }
                    None => {
                        return match self.forwarded.get(&session) {
                            Some(left) if left.generation + 1 >= generation => Response::Duplicate,
                            _ => Response::NotFound,
                        };
                    }
                }
                let causal = if self.active_protocol_version() >= 4 {
                    self.sessions
                        .get(&session)
                        .map(|s| (s.mutation_revision, s.mutable_projection, Some(s.branch)))
                        .unwrap_or_default()
                } else {
                    (0, false, None)
                };
                // The move waited for the epoch to hand off or expire; a
                // reservation still open is a call that died mid-way.
                if let Some(left) = self.sessions.remove(&session) {
                    self.allowances
                        .close_dangling(left.tenant.as_deref(), session);
                    self.deleted_discard.push(left);
                }
                self.forwarded.insert(
                    session,
                    Left {
                        shard,
                        generation: generation - 1,
                        history_branch: causal.2,
                        mutation_revision: causal.0,
                        mutable_projection: causal.1,
                    },
                );
                changes.push(Change::Session(session));
                Response::Ok
            }
            Command::Drop {
                session,
                shard,
                generation,
            } => {
                match self.sessions.get(&session) {
                    Some(s) if s.placement == Placement::Prepared && s.generation <= generation => {
                    }
                    Some(_) => {
                        return Response::Rejected {
                            reason: "not a stale prepared copy".into(),
                        };
                    }
                    None => {
                        return match self.forwarded.contains_key(&session) {
                            true => Response::Duplicate,
                            false => Response::NotFound,
                        };
                    }
                }
                let active4 = self.active_protocol_version() >= 4;
                if let Some(s) = self.sessions.remove(&session) {
                    self.forwarded.insert(
                        session,
                        Left {
                            shard,
                            generation: s.generation,
                            history_branch: active4.then_some(s.branch),
                            mutation_revision: if active4 { s.mutation_revision } else { 0 },
                            mutable_projection: active4 && s.mutable_projection,
                        },
                    );
                }
                changes.push(Change::Session(session));
                Response::Ok
            }
            _ => unreachable!("movement dispatch"),
        }
    }
}
