use super::*;

/// Map a tonic gRPC status to the appropriate AgentLoopError variant.
///
/// Preserves the semantic meaning of gRPC status codes so that callers
/// (e.g. retry logic in the durable engine) can distinguish transient
/// transport errors from permanent domain errors.
pub(crate) fn grpc_status_to_error(status: tonic::Status) -> AgentLoopError {
    let msg = status.message().to_string();
    match status.code() {
        tonic::Code::NotFound if msg == "Model not configured" => {
            AgentLoopError::model_not_configured()
        }
        tonic::Code::NotFound => {
            // The control plane names a deleted session as `Session not
            // found: <id>` (e.g. an event write after the delete, EVE-1235);
            // keep it typed so the turn driver stops the turn quietly.
            if let Some(session_id) = msg
                .strip_prefix("Session not found: ")
                .and_then(|id| id.parse::<SessionId>().ok())
            {
                AgentLoopError::session_not_found(session_id)
            } else if msg.contains("Session") {
                AgentLoopError::store(format!("Session not found: {msg}"))
            } else if msg.contains("Agent") {
                AgentLoopError::store(format!("Agent not found: {msg}"))
            } else if msg.contains("Harness") {
                AgentLoopError::store(format!("Harness not found: {msg}"))
            } else {
                AgentLoopError::store(format!("Not found: {msg}"))
            }
        }
        tonic::Code::InvalidArgument => AgentLoopError::config(format!("Invalid argument: {msg}")),
        tonic::Code::Unavailable => AgentLoopError::store(format!("Service unavailable: {msg}")),
        tonic::Code::ResourceExhausted => {
            let msg_lower = msg.to_ascii_lowercase();
            if msg_lower.contains("message")
                || msg_lower.contains("payload")
                || msg_lower.contains("size")
                || msg_lower.contains("too large")
                || msg_lower.contains("context length")
            {
                AgentLoopError::request_too_large(msg)
            } else {
                AgentLoopError::store(format!("Resource exhausted: {msg}"))
            }
        }
        // tonic's answer to a message past the size cap. It is the same size on
        // every attempt, so it fails the turn instead of retrying it forever.
        tonic::Code::OutOfRange if msg.contains("message length too large") => {
            AgentLoopError::config(format!("Message exceeds the gRPC size cap: {msg}"))
        }
        // The worker's own credentials failed: a deployment fault.
        tonic::Code::Unauthenticated => AgentLoopError::config(format!("Auth error: {msg}")),
        // The control plane refused this run: an authorization decision the
        // agent should see. Server refusal messages are written for it
        // (THREAT[TM-TRIGGER-006]: no internal detail).
        tonic::Code::PermissionDenied => AgentLoopError::refused(msg),
        _ => AgentLoopError::store(format!("gRPC error ({}): {msg}", status.code())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_model_stays_actionable_and_is_not_retried_as_a_store_failure() {
        let error = grpc_status_to_error(tonic::Status::not_found("Model not configured"));
        assert!(matches!(error, AgentLoopError::ModelNotConfigured));
        assert!(error.is_non_retryable());
    }
}
