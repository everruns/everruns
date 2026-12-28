//! Protocol4 causal mutable projections; snapshots establish a durable CP floor.
use crate::dp::{MutableStamp, Record};
use crate::session_records::RecordOp;
use crate::state::{Change, Command, Placement, Response, SessionState, ShardState};
use everruns_contracts::typed_id::SessionId;

pub(crate) fn mirrors(op: &RecordOp) -> bool {
    !matches!(
        op,
        RecordOp::CodeClaim { .. }
            | RecordOp::CodeSettle { .. }
            | RecordOp::Dream { .. }
            | RecordOp::RetireRetained { .. }
    )
}
fn rejected(reason: &str) -> Response {
    Response::Rejected {
        reason: reason.into(),
    }
}
pub(crate) fn stamp(state: &SessionState, revision: u64) -> MutableStamp {
    MutableStamp {
        history_branch: state.branch,
        generation: state.generation,
        revision,
    }
}
fn attach(record: &mut Record, stamp: MutableStamp) {
    match record {
        Record::SessionResource { stamp: value, .. } | Record::Lease { stamp: value, .. } => {
            *value = Some(stamp)
        }
        _ => unreachable!("mutable records only"),
    }
}

/// Count typed data before materializing JSON clones. This limit matches the
/// existing feed encoded-byte budget; map count alone would permit GiB clones.
pub(crate) fn encoded_size(
    value: &impl serde::Serialize,
    limit: usize,
) -> Result<usize, &'static str> {
    struct Count {
        bytes: usize,
        limit: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let next = self.bytes.saturating_add(data.len());
            if next > self.limit {
                return Err(std::io::Error::other("mutable projection byte budget"));
            }
            self.bytes = next;
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count { bytes: 0, limit };
    serde_json::to_writer(&mut count, value).map_err(
        |_| "mutable projection exceeds4MiB catalog/feed budget; reduce resource/lease metadata",
    )?;
    Ok(count.bytes)
}
pub(crate) fn validate_catalog(state: &SessionState) -> Result<(), &'static str> {
    encoded_size(
        &(
            &state.platform.records.resources,
            &state.platform.records.leases,
        ),
        crate::dp::FEED_INGEST_MAX_BYTES,
    )?;
    Ok(())
}
pub(crate) fn validate(records: &[Record]) -> Result<(), &'static str> {
    if records.len() > 769 {
        return Err("mutable snapshot exceeds registry count budget");
    }
    let mut total = 0;
    for record in records {
        let key_bytes = match record {
            Record::SessionResource { resource_id, .. } => resource_id.len(),
            Record::Lease { lease, .. } => ["provider", "resource_type", "external_id"]
                .iter()
                .map(|key| {
                    lease
                        .get(key)
                        .and_then(serde_json::Value::as_str)
                        .map_or(0, str::len)
                })
                .sum(),
            _ => 0,
        };
        if key_bytes > 1024 {
            return Err(
                "mutable resource identity exceeds storage index budget (1024 UTF-8 bytes)",
            );
        }
        // Reserve transport metadata room; configured source labels are
        // independently bounded at ingress. Each record can progress alone.
        total += encoded_size(
            record,
            (crate::dp::FEED_INGEST_MAX_BYTES - (64 << 10))
                .min(crate::dp::FEED_INGEST_MAX_BYTES - total),
        )?;
    }
    Ok(())
}

pub(crate) fn snapshot(
    state: &SessionState,
    session: SessionId,
    revision: u64,
) -> Result<Vec<Record>, &'static str> {
    validate_catalog(state)?;
    encoded_size(&state.labels, 4096)?;
    let stamp = stamp(state, revision);
    let mut out = vec![Record::MutableReset {
        session_id: session.to_string(),
        stamp,
    }];
    for entry in state.platform.records.resources.values() {
        out.push(Record::SessionResource {
            session_id: session.to_string(),
            stamp: Some(stamp),
            resource_id: entry.resource_id.clone(),
            resource: serde_json::json!(entry),
        });
    }
    for entry in state.platform.records.leases.values() {
        out.push(Record::Lease {
            session_id: session.to_string(),
            stamp: Some(stamp),
            lease: serde_json::json!(entry),
        });
    }
    validate(&out)?;
    Ok(out)
}

pub(crate) fn apply_records(
    state: &mut SessionState,
    session: SessionId,
    op: RecordOp,
    now_ms: i64,
    active4: bool,
    changes: &mut Vec<Change>,
    notices: &mut Vec<Record>,
) -> Response {
    if mirrors(&op) && crate::state::mutable_recovery::blocked(state) {
        if !crate::state::mutable_recovery::cleanup(&op) {
            return rejected("mutable projection branch awaits authoritative recovery");
        }
        let Some(next) = state.next_mutation_revision() else {
            return rejected("session mutation revision exhausted");
        };
        // Cleanup may reduce a legacy oversized catalog while recovery waits.
        // It cannot emit an unstamped/unauthorized mirror mutation. The later
        // authorized full baseline publishes the cleaned current catalog.
        let mut discarded = Vec::new();
        let before = changes.len();
        let response =
            crate::session_records::apply(state, session, op, now_ms, changes, &mut discarded);
        if changes.len() > before {
            state.mutation_revision = next;
            state.mutable_catalog_size = None;
        }
        return response;
    }
    if !active4 || !state.mutable_projection || !mirrors(&op) {
        return crate::session_records::apply(state, session, op, now_ms, changes, notices);
    }
    if let Err(error) = encoded_size(&op, crate::dp::FEED_INGEST_MAX_BYTES) {
        return rejected(error);
    }
    let Some(next) = state.next_mutation_revision() else {
        return rejected("session mutation revision exhausted");
    };
    // Stage only the touched resource/lease entries. Catalog byte totals are
    // exact incremental counters, independent of map iteration order.
    let mut delta = match crate::state::mutable_catalog::Staged::new(state, session, &op) {
        Ok(delta) => delta,
        Err(error) => return rejected(error),
    };
    let mut staged_changes = Vec::new();
    let mut staged = Vec::new();
    let result = crate::session_records::apply(
        &mut delta.working,
        session,
        op,
        now_ms,
        &mut staged_changes,
        &mut staged,
    );
    if matches!(result, Response::Rejected { .. }) {
        return result;
    }
    if !staged.is_empty() {
        let stamp = stamp(state, next);
        let size = match delta.size(state, session, stamp) {
            Ok(size) => size,
            Err(error) => return rejected(error),
        };
        if next.saturating_sub(state.mutable_baseline_revision) >= 512 {
            staged = match delta.snapshot(state, session, next) {
                Ok(value) => value,
                Err(error) => return rejected(error),
            };
        } else {
            for record in &mut staged {
                attach(record, stamp);
            }
            if let Err(error) = validate(&staged) {
                return rejected(error);
            }
        }
        if staged
            .iter()
            .any(|r| matches!(r, Record::MutableReset { .. }))
        {
            state.mutable_baseline_revision = next;
        }
        state.mutation_revision = next;
        state.mutable_catalog_size = Some(size);
    }
    delta.commit(state);
    changes.extend(staged_changes);
    notices.extend(staged);
    result
}

impl ShardState {
    pub(crate) fn apply_mutable_enable(
        &mut self,
        session: SessionId,
        generation: u64,
        branch: u64,
        expected: u64,
        now_ms: i64,
        changes: &mut Vec<Change>,
    ) -> Response {
        if self.active_protocol_version() < 4 {
            return rejected("mutable projections require protocol4");
        }
        let index = self.last_applied.map_or(0, |id| id.index);
        let Some(state) = self.sessions.get_mut(&session) else {
            return self.missing(session);
        };
        if state.mutable_projection {
            return Response::Duplicate;
        }
        if state.tenant.is_none() {
            return rejected("assign session ownership before enabling mutable projections");
        }
        if state.placement != Placement::Live
            || state.generation != generation
            || state.branch != branch
            || state.mutation_revision != expected
        {
            return rejected("mutable projection source changed; retry enable");
        }
        let Some(next) = state.next_mutation_revision() else {
            return rejected("session mutation revision exhausted");
        };
        let notices = match snapshot(state, session, next) {
            Ok(value) => value,
            Err(error) => return rejected(error),
        };
        state.mutable_catalog_size = match crate::state::mutable_catalog::full_size(state, session)
        {
            Ok(size) => Some(size),
            Err(error) => return rejected(error),
        };
        let _ = (next, notices, index, now_ms);
        state.mutable_projection = true;
        crate::state::mutable_recovery::suspend(state, false);
        changes.push(Change::Session(session));
        Response::Ok
    }
}

pub(crate) fn requests_mutable(command: &Command) -> bool {
    match command {
        Command::Platform {
            action: crate::platform::Op::Records(op),
            ..
        } => mirrors(op),
        Command::Batch { commands } | Command::Chain { commands } => {
            commands.iter().any(requests_mutable)
        }
        _ => false,
    }
}

pub(crate) fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests;
