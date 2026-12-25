//! Structural diagnostics, separate from the sampled payload estimate/ledger.
//!
//! Vec/VecDeque backing is capacity * element size, and slack is the unused
//! portion. These are exact nominal Rust allocation layouts, not allocator
//! rounding/RSS. Inline map values and collection entry counts do not include
//! hash control bytes, B-tree nodes, JSON payloads or shared Arc allocations.
//! Nothing here is subtracted from the unaccounted-heap soak gate.
use crate::state::ShardState;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Buffer {
    pub items: u64,
    pub capacity_items: u64,
    pub backing_bytes: u64,
    pub slack_bytes: u64,
}
impl Buffer {
    fn add<T>(&mut self, len: usize, capacity: usize) {
        let slot = std::mem::size_of::<T>() as u64;
        self.items = self.items.saturating_add(len as u64);
        self.capacity_items = self.capacity_items.saturating_add(capacity as u64);
        self.backing_bytes = self
            .backing_bytes
            .saturating_add((capacity as u64).saturating_mul(slot));
        self.slack_bytes = self
            .slack_bytes
            .saturating_add((capacity.saturating_sub(len) as u64).saturating_mul(slot));
    }
    fn vec<T>(&mut self, values: &Vec<T>) {
        self.add::<T>(values.len(), values.capacity());
    }
    fn deque<T>(&mut self, values: &std::collections::VecDeque<T>) {
        self.add::<T>(values.len(), values.capacity());
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StateMemory {
    pub events: Buffer,
    pub segments: Buffer,
    pub checkpoints: Buffer,
    pub authority_buffers: Buffer,
    pub workspace_reply_buffers: Buffer,
    pub feed_buffer: Buffer,
    pub sessions: u64,
    pub session_table_capacity: u64,
    /// Live typed SessionState values; excludes HashMap buckets/control/slack.
    pub session_values_inline_bytes: u64,
    /// One authority per live session. Excludes transient snapshot copies,
    /// Arc counters and nested buffers.
    #[serde(default)]
    pub authority_struct_bytes: u64,
    pub session_string_backing_bytes: u64,
    pub forwarded: u64,
    pub forwarded_table_capacity: u64,
    pub directory: u64,
    pub directory_table_capacity: u64,
    pub authority_records: u64,
    pub authority_commands: u64,
    pub authority_terminal_events: u64,
    pub authority_values: u64,
    pub authority_secrets: u64,
    pub workspace_entries: u64,
    pub database_entries: u64,
    pub platform_records: u64,
    pub definition_references: u64,
    pub pending_definitions: u64,
    pub snapshot_definition_entries: u64,
    pub orgs: u64,
    pub org_agents: u64,
    pub org_connections: u64,
    pub org_secrets: u64,
    pub command_assemblies: u64,
}
impl StateMemory {
    /// O(sessions + orgs + labels), without cloning/serializing event or JSON
    /// payloads and without allocating temporary collections under the lock.
    pub fn of(state: &ShardState) -> Self {
        let mut out = Self {
            sessions: state.sessions.len() as u64,
            session_table_capacity: state.sessions.capacity() as u64,
            session_values_inline_bytes: (state.sessions.len() as u64)
                .saturating_mul(std::mem::size_of::<crate::state::SessionState>() as u64),
            authority_struct_bytes: (state.sessions.len() as u64)
                .saturating_mul(std::mem::size_of::<crate::authority::Authority>() as u64),
            forwarded: state.forwarded.len() as u64,
            forwarded_table_capacity: state.forwarded.capacity() as u64,
            directory: state.directory.len() as u64,
            directory_table_capacity: state.directory.capacity() as u64,
            snapshot_definition_entries: state.definitions.len() as u64,
            orgs: state.orgs.orgs.len() as u64,
            command_assemblies: state.parts.len() as u64,
            ..Default::default()
        };
        out.feed_buffer.deque(&state.feed.records);
        for s in state.sessions.values() {
            out.events.vec(&s.events);
            out.segments.vec(&s.segments);
            out.checkpoints.vec(&s.checkpoints);
            let a = &s.authority;
            out.authority_buffers.vec(&a.pending);
            out.authority_buffers.deque(&a.pending_inputs);
            out.authority_buffers.deque(&a.claim_replies);
            out.authority_buffers.deque(&a.release_replies);
            out.authority_buffers.deque(&a.take_replies);
            out.authority_buffers.deque(&a.finished);
            out.authority_records += a.records.len() as u64;
            out.authority_commands += a.commands.len() as u64;
            out.authority_terminal_events += a.terminal.len() as u64;
            out.authority_values += a.values.len() as u64;
            out.authority_secrets += a.secrets.len() as u64;
            out.workspace_entries += s.files.entries.len() as u64;
            out.database_entries += s.sqldb.entries.len() as u64;
            out.workspace_reply_buffers.deque(&s.files.ops);
            out.workspace_reply_buffers.deque(&s.sqldb.ops);
            out.platform_records += (s.platform.schedules.len()
                + s.platform.tasks.len()
                + s.platform.task_messages.len()
                + s.platform.task_push_configs.len()) as u64;
            out.definition_references += u64::from(!s.definition.is_null());
            out.pending_definitions += u64::from(s.next_definition.is_some());
            out.session_string_backing_bytes += (s.agent.capacity()
                + s.tenant.as_ref().map_or(0, String::capacity)
                + s.definition_ref.as_ref().map_or(0, String::capacity))
                as u64;
            for (key, value) in &s.labels {
                out.session_string_backing_bytes += (key.capacity() + value.capacity()) as u64;
            }
        }
        for org in state.orgs.orgs.values() {
            out.org_agents += org.agents.len() as u64;
            out.org_connections += org.connections.len() as u64;
            out.org_secrets += org.secrets.len() as u64;
        }
        out
    }

    pub(crate) fn write_metrics(&self, w: &mut crate::prom::Writer) {
        for (name, help, value) in [
            (
                "agentd_state_event_buffer_bytes",
                "Nominal Event Vec backing; overlaps the event estimate and is not additive heap attribution.",
                self.events.backing_bytes,
            ),
            (
                "agentd_state_event_buffer_slack_bytes",
                "Unused Event Vec element storage, excluding allocator rounding.",
                self.events.slack_bytes,
            ),
            (
                "agentd_state_segment_buffer_bytes",
                "Nominal segment-reference Vec backing.",
                self.segments.backing_bytes,
            ),
            (
                "agentd_state_checkpoint_buffer_bytes",
                "Nominal checkpoint Vec backing, excluding nested payloads.",
                self.checkpoints.backing_bytes,
            ),
            (
                "agentd_state_authority_struct_bytes",
                "Authority structs owned by live sessions, excluding nested payloads.",
                self.authority_struct_bytes,
            ),
            (
                "agentd_state_authority_buffer_bytes",
                "Nominal authority Vec/VecDeque backing, excluding nested payloads.",
                self.authority_buffers.backing_bytes,
            ),
            (
                "agentd_state_workspace_reply_buffer_bytes",
                "Nominal workspace/database reply deque backing, excluding nested JSON.",
                self.workspace_reply_buffers.backing_bytes,
            ),
            (
                "agentd_state_feed_buffer_bytes",
                "Nominal feed deque backing, excluding record payloads.",
                self.feed_buffer.backing_bytes,
            ),
            (
                "agentd_state_session_value_inline_bytes",
                "Live SessionState inline footprints, excluding table overhead and nested allocations.",
                self.session_values_inline_bytes,
            ),
            (
                "agentd_state_session_string_backing_bytes",
                "Session identity and label String capacities; excludes other metadata strings.",
                self.session_string_backing_bytes,
            ),
            (
                "agentd_state_session_table_capacity",
                "Session HashMap entry capacity, not allocated bucket bytes.",
                self.session_table_capacity,
            ),
            (
                "agentd_state_authority_record_entries",
                "Retained Framework authority records.",
                self.authority_records,
            ),
            (
                "agentd_state_authority_command_entries",
                "Retained command receipts.",
                self.authority_commands,
            ),
            (
                "agentd_state_authority_terminal_entries",
                "Retained terminal event copies.",
                self.authority_terminal_events,
            ),
            (
                "agentd_state_workspace_entries",
                "Resident workspace list entries.",
                self.workspace_entries,
            ),
            (
                "agentd_state_platform_record_entries",
                "Schedule/task/channel/config map entries; nested allocations excluded.",
                self.platform_records,
            ),
        ] {
            w.gauge(name, help, value as f64);
        }
        w.counter(
            "agentd_state_event_buffer_compactions_total",
            "Sparse/empty event buffers whose nominal capacity was reduced.",
            crate::stream::event_buffer::COMPACTIONS.load(Ordering::Relaxed) as f64,
        );
        w.counter(
            "agentd_state_event_buffer_reclaimed_bytes_total",
            "Nominal Event buffer capacity released; not measured RSS or jemalloc delta.",
            crate::stream::event_buffer::RECLAIMED_BYTES.load(Ordering::Relaxed) as f64,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_high_water_vectors_are_visible_without_inventing_payload_bytes() {
        let id = everruns_contracts::typed_id::SessionId::new();
        let mut state = ShardState::default();
        let mut session = crate::state::SessionState::default();
        session.events.reserve(8192);
        session.segments.reserve(128);
        let event_capacity = session.events.capacity();
        let segment_capacity = session.segments.capacity();
        state.sessions.insert(id, session);
        let measured = StateMemory::of(&state);
        assert_eq!(
            measured.authority_struct_bytes,
            std::mem::size_of::<crate::authority::Authority>() as u64
        );
        assert_eq!(measured.events.items, 0);
        assert_eq!(
            measured.events.backing_bytes,
            event_capacity as u64 * std::mem::size_of::<everruns_core::events::Event>() as u64
        );
        assert_eq!(measured.events.slack_bytes, measured.events.backing_bytes);
        assert_eq!(
            measured.segments.backing_bytes,
            segment_capacity as u64 * std::mem::size_of::<crate::store::SegRef>() as u64
        );
        assert_eq!(
            measured.session_values_inline_bytes,
            std::mem::size_of::<crate::state::SessionState>() as u64
        );
    }
}
