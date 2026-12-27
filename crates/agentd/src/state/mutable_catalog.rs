//! Incremental encoded-size accounting and one-key staging for mutable mirrors.
use crate::dp::{MutableStamp, Record};
use crate::session_records::{MAX_RESOURCES, RecordOp, lease_key};
use crate::state::mutable_projection::encoded_size;
use crate::state::{MutableCatalogSize, SessionState};
use everruns_contracts::runtime::LeasedResource;
use everruns_contracts::runtime::session_resource::SessionResourceEntry;
use everruns_contracts::typed_id::SessionId;

const LIMIT: usize = crate::dp::FEED_INGEST_MAX_BYTES;
const ZERO: MutableStamp = MutableStamp {
    history_branch: 0,
    generation: 0,
    revision: 0,
};
#[derive(serde::Serialize)]
#[serde(tag = "type")]
enum Notice<'a> {
    SessionResource {
        session_id: &'a str,
        stamp: MutableStamp,
        resource_id: &'a str,
        resource: &'a SessionResourceEntry,
    },
    Lease {
        session_id: &'a str,
        stamp: MutableStamp,
        lease: &'a LeasedResource,
    },
}
fn measure(state: &SessionState, session: SessionId) -> Result<MutableCatalogSize, &'static str> {
    let records = &state.platform.records;
    let catalog_bytes = encoded_size(&(&records.resources, &records.leases), LIMIT)?;
    let name = session.to_string();
    let mut notice_bytes = 0usize;
    for (key, value) in &records.resources {
        if key != &value.resource_id || value.session_id != session || key.len() > 1024 {
            return Err("mutable resource identity is invalid or exceeds storage index budget");
        }
        notice_bytes += encoded_size(
            &Notice::SessionResource {
                session_id: &name,
                stamp: ZERO,
                resource_id: &value.resource_id,
                resource: value,
            },
            LIMIT - notice_bytes,
        )?;
    }
    for (key, value) in &records.leases {
        if *key != lease_key(&value.provider, &value.resource_type, &value.external_id)
            || value.session_id != Some(session)
            || value.provider.len() + value.resource_type.len() + value.external_id.len() > 1024
        {
            return Err("mutable lease identity is invalid or exceeds storage index budget");
        }
        notice_bytes += encoded_size(
            &Notice::Lease {
                session_id: &name,
                stamp: ZERO,
                lease: value,
            },
            LIMIT - notice_bytes,
        )?;
    }
    Ok(MutableCatalogSize {
        catalog_bytes,
        notice_bytes,
    })
}
pub(crate) fn full_size(
    state: &SessionState,
    session: SessionId,
) -> Result<MutableCatalogSize, &'static str> {
    encoded_size(&state.labels, 4096)?;
    let size = measure(state, session)?;
    baseline_size(
        size,
        state.platform.records.resources.len() + state.platform.records.leases.len(),
        session,
        crate::state::mutable_projection::stamp(state, state.mutation_revision),
    )?;
    Ok(size)
}
fn nonempty(state: &SessionState) -> usize {
    usize::from(!state.platform.records.resources.is_empty())
        + usize::from(!state.platform.records.leases.is_empty())
}
pub(crate) fn baseline_size(
    size: MutableCatalogSize,
    count: usize,
    session: SessionId,
    stamp: MutableStamp,
) -> Result<usize, &'static str> {
    let zero = encoded_size(&ZERO, 512)?;
    let delta = encoded_size(&stamp, 512)? - zero;
    let reset = Record::MutableReset {
        session_id: session.to_string(),
        stamp,
    };
    let total = 2 + encoded_size(&reset, 512)? + count + size.notice_bytes + count * delta;
    // Reserve digit growth across future moves/restores/counter increments.
    let largest = MutableStamp {
        history_branch: u64::MAX,
        generation: u64::MAX,
        revision: u64::MAX,
    };
    let max_delta = encoded_size(&largest, 512)? - zero;
    let reserved =
        2 + encoded_size(
            &Record::MutableReset {
                session_id: session.to_string(),
                stamp: largest,
            },
            512,
        )? + count
            + size.notice_bytes
            + count * max_delta;
    if reserved > LIMIT {
        return Err("mutable snapshot exceeds4MiB catalog/feed budget; reduce metadata");
    }
    Ok(total)
}

pub(crate) struct Staged {
    pub working: SessionState,
    pub resource: Option<String>,
    pub lease: Option<String>,
    before: MutableCatalogSize,
    catalog: MutableCatalogSize,
    old_partial_nonempty: usize,
    old_resource_count: usize,
    old_lease_count: usize,
    full_nonempty: usize,
}
impl Staged {
    pub(crate) fn new(
        state: &SessionState,
        session: SessionId,
        op: &RecordOp,
    ) -> Result<Self, &'static str> {
        let records = &state.platform.records;
        let (resource, lease) = match op {
            RecordOp::RegisterResource { entry } => {
                if !records.resources.contains_key(&entry.resource_id)
                    && records.resources.len() >= MAX_RESOURCES
                {
                    return Err("resource registry capacity exhausted");
                }
                (Some(entry.resource_id.clone()), None)
            }
            RecordOp::ResourceStatus { resource_id, .. }
            | RecordOp::DeregisterResource { resource_id } => (Some(resource_id.clone()), None),
            RecordOp::UpsertLease { input, id } => {
                let key = lease_key(&input.provider, &input.resource_type, &input.external_id);
                if !records.leases.contains_key(&key) && records.leases.len() >= MAX_RESOURCES {
                    return Err("lease registry capacity exhausted");
                }
                let id = records.leases.get(&key).map_or(*id, |lease| lease.id);
                (Some(id.to_string()), Some(key))
            }
            RecordOp::ReleaseLease {
                provider,
                resource_type,
                external_id,
            }
            | RecordOp::ClaimLease {
                provider,
                resource_type,
                external_id,
                ..
            }
            | RecordOp::LeaseCleaned {
                provider,
                resource_type,
                external_id,
                ..
            } => {
                let key = lease_key(provider, resource_type, external_id);
                (
                    records.leases.get(&key).map(|lease| lease.id.to_string()),
                    Some(key),
                )
            }
            _ => return Err("not a mutable registry operation"),
        };
        let catalog = match state.mutable_catalog_size {
            Some(size) => size,
            None => full_size(state, session)?,
        };
        let mut working = SessionState {
            branch: state.branch,
            generation: state.generation,
            ..Default::default()
        };
        if let Some(key) = resource.as_ref()
            && let Some(value) = records.resources.get(key)
        {
            working
                .platform
                .records
                .resources
                .insert(key.clone(), value.clone());
        }
        if let Some(key) = lease.as_ref()
            && let Some(value) = records.leases.get(key)
        {
            working
                .platform
                .records
                .leases
                .insert(key.clone(), value.clone());
        }
        let before = measure(&working, session)?;

        let old_resource_count = working.platform.records.resources.len();
        let old_lease_count = working.platform.records.leases.len();
        let old_partial_nonempty = nonempty(&working);
        Ok(Self {
            working,
            resource,
            lease,
            before,
            catalog,
            old_partial_nonempty,
            old_resource_count,
            old_lease_count,
            full_nonempty: nonempty(state),
        })
    }
    pub(crate) fn size(
        &self,
        state: &SessionState,
        session: SessionId,
        stamp: MutableStamp,
    ) -> Result<MutableCatalogSize, &'static str> {
        let after = measure(&self.working, session)?;
        let resources = state.platform.records.resources.len() - self.old_resource_count
            + self.working.platform.records.resources.len();
        let leases = state.platform.records.leases.len() - self.old_lease_count
            + self.working.platform.records.leases.len();
        let new_nonempty = usize::from(resources > 0) + usize::from(leases > 0);
        // JSON tuple has7 structural bytes; nonempty maps each omit one
        // trailing contribution comma. All subtraction is on checked totals.
        let old_contribution = self.before.catalog_bytes - 7 + self.old_partial_nonempty;
        let new_contribution = after.catalog_bytes - 7 + nonempty(&self.working);
        let catalog_bytes = self
            .catalog
            .catalog_bytes
            .checked_sub(old_contribution)
            .and_then(|v| v.checked_add(new_contribution + self.full_nonempty))
            .and_then(|v| v.checked_sub(new_nonempty))
            .ok_or("invalid cached mutable catalog size")?;
        let notice_bytes = self
            .catalog
            .notice_bytes
            .checked_sub(self.before.notice_bytes)
            .and_then(|v| v.checked_add(after.notice_bytes))
            .ok_or("invalid cached mutable notice size")?;
        let size = MutableCatalogSize {
            catalog_bytes,
            notice_bytes,
        };
        if catalog_bytes > LIMIT {
            return Err("mutable catalog exceeds4MiB encoded budget");
        }
        baseline_size(size, resources + leases, session, stamp)?;
        Ok(size)
    }
    pub(crate) fn snapshot(
        &self,
        state: &SessionState,
        session: SessionId,
        revision: u64,
    ) -> Result<Vec<Record>, &'static str> {
        // Full clone only at the periodic baseline, never ordinary mutations.
        let mut full = SessionState {
            branch: state.branch,
            generation: state.generation,
            ..Default::default()
        };
        full.platform.records.resources = state.platform.records.resources.clone();
        full.platform.records.leases = state.platform.records.leases.clone();
        if let Some(key) = self.resource.as_ref() {
            full.platform.records.resources.remove(key);
            if let Some(value) = self.working.platform.records.resources.get(key) {
                full.platform
                    .records
                    .resources
                    .insert(key.clone(), value.clone());
            }
        }
        if let Some(key) = self.lease.as_ref() {
            full.platform.records.leases.remove(key);
            if let Some(value) = self.working.platform.records.leases.get(key) {
                full.platform
                    .records
                    .leases
                    .insert(key.clone(), value.clone());
            }
        }
        crate::state::mutable_projection::snapshot(&full, session, revision)
    }
    pub(crate) fn commit(mut self, state: &mut SessionState) {
        if let Some(key) = self.resource {
            state.platform.records.resources.remove(&key);
            if let Some(value) = self.working.platform.records.resources.remove(&key) {
                state.platform.records.resources.insert(key, value);
            }
        }
        if let Some(key) = self.lease {
            state.platform.records.leases.remove(&key);
            if let Some(value) = self.working.platform.records.leases.remove(&key) {
                state.platform.records.leases.insert(key, value);
            }
        }
    }
}
