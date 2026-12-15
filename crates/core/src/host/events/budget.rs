//! The byte budget of one history projection.

use std::collections::VecDeque;

use super::ProjectedMessage;

/// Bytes of message JSON one [`EventHistory`] projection keeps in memory.
///
/// Decision (2026-12-04 hardening): the event cap above bounds how many
/// envelopes a projection reads, not how big they are, so an uncompacted
/// session full of large tool results could still load gigabytes into one
/// turn. Past this budget the projection keeps the newest messages, the way
/// v1's history read keeps the newest rows. It starts the kept window at a
/// person's input when it can, so no tool result outlives the assistant
/// message that asked for it. 32 MiB of JSON is far more than any model
/// context holds; the window only matters for a session that never compacted.
pub const MAX_EVENT_HISTORY_BYTES: usize = 32 << 20;

/// After trimming the head, start the window at a person's input, else at an
/// assistant message, so no tool result is kept without its tool call. When
/// neither is left (one enormous tool result), keep what is there.
pub(super) fn start_at_a_turn_boundary(projected: &mut VecDeque<ProjectedMessage>) {
    let starts = |kind: &str| projected.iter().position(|item| item.event_type == kind);
    if let Some(at) = starts(crate::events::INPUT_MESSAGE)
        .or_else(|| starts(crate::events::OUTPUT_MESSAGE_COMPLETED))
    {
        projected.drain(..at);
    }
}
