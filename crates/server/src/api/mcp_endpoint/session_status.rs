use super::{AppState, ResolvedOrg, dispatch_command};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::events::{CONVERSATION_MESSAGE, OUTPUT_MESSAGE_COMPLETED};
use serde_json::json;

pub(super) async fn latest_output(
    session_id: &str,
    org: &ResolvedOrg,
    state: &AppState,
) -> Result<Option<String>, String> {
    // A status snapshot must not depend on the caller's incremental event page.
    // Read backwards in bounded pages: commentary can outnumber an entire page,
    // and a silent turn must not erase what the agent last said.
    let mut before_sequence = None;
    loop {
        let result = dispatch_command(
            "list_events",
            json!({
                "session_id": session_id,
                "types": [OUTPUT_MESSAGE_COMPLETED, CONVERSATION_MESSAGE],
                "order_desc": true,
                "before_sequence": before_sequence,
                "limit": 50,
            }),
            org,
            state,
        )
        .await?;
        let events = result["data"].as_array().ok_or("Invalid event page")?;
        if let Some(text) = events.iter().find_map(|event| {
            everruns_core::conversation::said_in_event(
                event.get("type")?.as_str()?,
                event.get("data")?,
            )
        }) {
            return Ok(Some(text));
        }
        let Some(last) = events.last() else {
            return Ok(None);
        };
        before_sequence = Some(last["sequence"].as_i64().ok_or("Missing event sequence")?);
    }
}

/// What the session's latest turn needs from a person that this client
/// cannot be asked for in the turn: sign-ins (an MCP server or connection
/// nobody is signed in to) and a parked secret question.
///
/// Decision: an MCP client has no Connect card, so a turn that stops on a
/// missing sign-in ends with the agent's reply alone. This puts the server,
/// who must act and an absolute console link in the status, so the client
/// can show the person a link instead of relaying a raw provider id.
/// Merge [`needs_from_person`] into a `session_get_status` result.
pub(super) async fn add_needs_from_person(
    result: &mut serde_json::Value,
    session_id: &str,
    org: &ResolvedOrg,
    state: &AppState,
) {
    if let serde_json::Value::Object(needs) = needs_from_person(session_id, org, state).await {
        for (key, value) in needs {
            result[key] = value;
        }
    }
}

async fn needs_from_person(
    session_id: &str,
    org: &ResolvedOrg,
    state: &AppState,
) -> serde_json::Value {
    let Ok(id) = session_id.parse::<everruns_contracts::typed_id::SessionId>() else {
        return json!({});
    };
    let Ok(Some(session)) = state.db.get_session(org.org_id, id).await else {
        return json!({});
    };
    let mut needs = json!({});
    match crate::domains::sessions::sign_in::latest_turn_sign_ins(
        &state.db,
        &session,
        Some(&state.auth.config.frontend_url),
    )
    .await
    {
        Ok(sign_ins) if !sign_ins.is_empty() => {
            needs["sign_in_needed"] = json!(sign_ins);
            needs["sign_in_hint"] = json!(
                "The agent could not use these until someone signs in. Show the person each \
                 url. For subject user, the connect tool can also start the sign-in for the \
                 caller's own account. Then send the agent a message to try again."
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "could not read the turn's sign-ins")
        }
    }
    if let Ok(pending) =
        crate::domains::agent_channels::api_sessions::session_pending_input(&state.db, &session)
            .await
    {
        let secrets: Vec<serde_json::Value> = pending
            .pending_questions
            .iter()
            .flat_map(|request| {
                request
                    .questions
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|question| question["kind"] == "secret")
                    .map(|question| {
                        json!({
                            "tool_call_id": request.tool_call_id,
                            "secret_name": question["secret_name"],
                            "purpose": question["purpose"],
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        if !secrets.is_empty() {
            needs["secret_needed"] = json!(secrets);
            needs["secret_hint"] = json!(
                "The agent is waiting for a secret. Call session_set_secret with this \
                 session_id and the secret_name: it gives the person a secure form, and the \
                 value never passes through you."
            );
        }
    }
    needs
}
