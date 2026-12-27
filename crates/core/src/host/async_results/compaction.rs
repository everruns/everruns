//! A fenced reduction becomes canonical protocol state before model dispatch.
use super::*;

impl AsyncTurn {
    pub(super) async fn begin_response(
        &self,
        replacement: Option<(i64, Vec<RuntimeMessage>)>,
    ) -> Result<Vec<RuntimeMessage>> {
        let mut state = self.state.lock().await;
        if let Some((sequence, mut messages)) = replacement {
            if !state.1.compaction_ready {
                return Err(AgentLoopError::config(
                    "async compaction requires a completed turn",
                ));
            }
            if state
                .1
                .compacted_through
                .is_none_or(|prior| sequence > prior)
            {
                for message in &mut messages {
                    if message.tool_call_id().is_some() {
                        mark_result_status(message);
                    }
                }
                state.1.transcript = messages;
                state.1.compacted_through = Some(sequence);
                state.1.inputs = state.1.transcript.iter().map(|m| m.id).collect();
                let retained: HashSet<_> = state.1.transcript.iter().map(|m| m.id).collect();
                state.1.sources.retain(|id, _| retained.contains(id));
            }
        }
        // Persist before opening the main stream. A crash before this save
        // may repeat only summary preparation, never an already-started turn.
        state.1.compaction_ready = false;
        self.save(&mut state).await?;
        Ok(state.1.transcript.clone())
    }
}
