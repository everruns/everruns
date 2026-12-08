//! A payload-free index of active schedule identities for bounded inventory.
//! Rows are rebuilt outside Raft apply on snapshot decode; only causal org
//! versions persist, so a restart cannot reuse a pre-change inventory token.
use crate::state::SessionState;
use everruns_contracts::typed_id::{ScheduleId, SessionId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Row {
    pub session: SessionId,
    pub schedule: ScheduleId,
    pub revision: u64,
    pub generation: u64,
    pub branch: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Inventory {
    versions: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    exhausted: BTreeSet<String>,
    #[serde(skip)]
    rows: BTreeMap<String, BTreeMap<String, Row>>,
    #[serde(skip)]
    sessions: BTreeMap<Uuid, (String, Vec<String>)>,
    #[serde(skip)]
    pending: BTreeMap<String, (SessionId, ScheduleId)>,
    #[serde(skip)]
    pending_sessions: BTreeMap<Uuid, Vec<String>>,
    #[serde(skip)]
    mutable_pending: BTreeSet<Uuid>,
}
impl Inventory {
    pub(crate) fn is_empty(&self) -> bool {
        self.versions.is_empty() && self.exhausted.is_empty()
    }
    pub(crate) fn contains(&self, session: SessionId) -> bool {
        self.sessions.contains_key(&session.uuid())
    }
    pub(crate) fn has_metered(&self) -> bool {
        self.rows.values().any(|rows| !rows.is_empty())
    }
    pub(crate) fn revision(&self, org: &str) -> Result<u64, String> {
        if self.exhausted.contains(org) {
            return Err("schedule inventory revision exhausted".into());
        }
        Ok(*self.versions.get(org).unwrap_or(&0))
    }
    pub(crate) fn page(&self, org: &str, after: Option<&str>) -> (Vec<Row>, bool, Option<String>) {
        use std::ops::Bound::{Excluded, Unbounded};
        let Some(rows) = self.rows.get(org) else {
            return (Vec::new(), false, None);
        };
        let mut iter = rows.range((Excluded(after.unwrap_or("").to_owned()), Unbounded));
        let page: Vec<_> = iter
            .by_ref()
            .take(crate::schedule_quota::PAGE)
            .map(|(key, row)| (key.clone(), row.clone()))
            .collect();
        let next = page.last().map(|(key, _)| key.clone());
        let more = iter.next().is_some();
        (page.into_iter().map(|(_, row)| row).collect(), more, next)
    }
    pub(crate) fn rebuild(&mut self, sessions: &HashMap<SessionId, SessionState>) {
        self.rows.clear();
        self.sessions.clear();
        self.pending.clear();
        self.pending_sessions.clear();
        self.mutable_pending.clear();
        for (&id, state) in sessions {
            self.replace(id, Some(state), false);
        }
    }
    pub(crate) fn mutable_pending_page(&self, after: Option<SessionId>) -> Vec<SessionId> {
        use std::ops::Bound::{Excluded, Unbounded};
        match after {
            Some(after) => self
                .mutable_pending
                .range((Excluded(after.uuid()), Unbounded))
                .take(8)
                .copied()
                .map(SessionId::from_uuid)
                .collect(),
            None => self
                .mutable_pending
                .iter()
                .take(8)
                .copied()
                .map(SessionId::from_uuid)
                .collect(),
        }
    }
    /// The cursor bounds recovery work per leader tick, even for a large shard.
    pub(crate) fn pending_page(&self, after: Option<&str>) -> Vec<(String, SessionId, ScheduleId)> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.pending
            .range((Excluded(after.unwrap_or("").to_owned()), Unbounded))
            .take(8)
            .map(|(key, (session, schedule))| (key.clone(), *session, *schedule))
            .collect()
    }
    /// Return whether active identity membership changed (moves count locally).
    pub(crate) fn replace(
        &mut self,
        id: SessionId,
        state: Option<&SessionState>,
        versioned: bool,
    ) -> bool {
        // UUID ordering is local to this derived index. Public typed IDs keep
        // their opaque identity contract and need no ordering implementation.
        let local_id = id.uuid();
        self.mutable_pending.remove(&local_id);
        if state.is_some_and(crate::mutable_recovery::blocked) {
            self.mutable_pending.insert(local_id);
        }
        if let Some(keys) = self.pending_sessions.remove(&local_id) {
            for key in keys {
                self.pending.remove(&key);
            }
        }
        if let Some(state) = state {
            let mut keys = Vec::new();
            for schedule in state.platform.quota_reauthorization_required.values() {
                let key = crate::schedule_quota::key(id, *schedule);
                self.pending.insert(key.clone(), (id, *schedule));
                keys.push(key);
            }
            if !keys.is_empty() {
                self.pending_sessions.insert(local_id, keys);
            }
        }
        let next = state
            .filter(|state| state.platform.active() > 0)
            .and_then(|state| {
                state.tenant.as_ref().map(|org| {
                    let rows: Vec<_> = state
                        .platform
                        .schedules
                        .values()
                        .filter(|s| s.enabled && s.deleted_at.is_none())
                        .map(|s| Row {
                            session: id,
                            schedule: s.id,
                            revision: state.mutation_revision,
                            generation: state.generation,
                            branch: state.branch,
                        })
                        .collect();
                    (org.clone(), rows)
                })
            })
            .filter(|(_, rows)| !rows.is_empty());
        let next_keys = next.as_ref().map(|(org, rows)| {
            (
                org.clone(),
                rows.iter()
                    .map(|row| crate::schedule_quota::key(row.session, row.schedule))
                    .collect::<Vec<_>>(),
            )
        });
        let previous = self.sessions.remove(&local_id);
        let changed = previous != next_keys;
        if let Some((org, keys)) = &previous {
            if let Some(rows) = self.rows.get_mut(org) {
                for key in keys {
                    rows.remove(key);
                }
            }
        }
        if let Some((org, rows)) = next {
            for row in rows {
                self.rows
                    .entry(org.clone())
                    .or_default()
                    .insert(crate::schedule_quota::key(row.session, row.schedule), row);
            }
        }
        if let Some(next) = next_keys.clone() {
            self.sessions.insert(local_id, next);
        }
        if changed && versioned {
            let orgs: BTreeSet<_> = previous
                .iter()
                .map(|(org, _)| org.clone())
                .chain(next_keys.iter().map(|(org, _)| org.clone()))
                .collect();
            for org in orgs {
                let version = self.versions.entry(org.clone()).or_default();
                match version.checked_add(1) {
                    Some(next) => *version = next,
                    None => {
                        self.exhausted.insert(org);
                    }
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutable_cursor_keeps_uuid_identity_order_across_rebuild_and_removal() {
        let mut sessions = HashMap::new();
        // The source map's order must not choose a page or strand a cursor.
        for value in [
            19, 3, 8, 1, 16, 10, 5, 13, 7, 18, 2, 11, 6, 15, 9, 4, 17, 12, 14,
        ] {
            let id = SessionId::from_uuid(Uuid::from_u128(value));
            let mut state = SessionState {
                tenant: Some("org".into()),
                ..Default::default()
            };
            crate::mutable_recovery::suspend(&mut state, false);
            sessions.insert(id, state);
        }
        let mut inventory = Inventory::default();
        inventory.rebuild(&sessions);
        let mut after = None;
        let mut observed = Vec::new();
        loop {
            let page = inventory.mutable_pending_page(after);
            assert!(page.len() <= 8);
            if page.is_empty() {
                break;
            }
            after = page.last().copied();
            observed.extend(page.into_iter().map(|id| id.uuid()));
        }
        assert_eq!(observed, (1..=19).map(Uuid::from_u128).collect::<Vec<_>>());
        let encoded = serde_json::to_value(&inventory).unwrap();
        assert!(encoded.get("mutable_pending").is_none());
        let mut restored: Inventory = serde_json::from_value(encoded).unwrap();
        restored.rebuild(&sessions);
        let cursor = SessionId::from_uuid(Uuid::from_u128(8));
        assert_eq!(
            restored
                .mutable_pending_page(Some(cursor))
                .into_iter()
                .map(|id| id.uuid())
                .collect::<Vec<_>>(),
            (9..=16).map(Uuid::from_u128).collect::<Vec<_>>()
        );
        let removed = SessionId::from_uuid(Uuid::from_u128(9));
        restored.replace(removed, None, false);
        assert_eq!(
            restored
                .mutable_pending_page(Some(cursor))
                .into_iter()
                .map(|id| id.uuid())
                .collect::<Vec<_>>(),
            (10..=17).map(Uuid::from_u128).collect::<Vec<_>>()
        );
    }
}
