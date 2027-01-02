//! Hold prompts in receive order until the session has accepted them.
//!
//! The session owns keyed deduplication. Slash commands, and sessions that
//! keep no admissions, have receipts that last as long as this connection.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_client_protocol::v1::schema as v1s;
use agent_client_protocol::v2 as acp2;
use agent_client_protocol::v2::schema as s;

use super::link::Link;
use super::session_not_found;
use super::translate::prompt_blocks;
use crate::acp::client::Peer;
use crate::acp::commands::CommandKind;
use crate::acp::protocol::{self, StopReason};
use crate::acp::server::{Live, Server};
use crate::acp::turn::{self, Admitted, Watch};
use crate::acp::{internal_error, invalid_params};
use crate::{CancellationToken, IdempotencyKey, InputMessage, MessageId};

pub(super) struct PendingPrompt {
    id: MessageId,
    keyed: bool,
    content: Vec<s::ContentBlock>,
    blocks: Vec<v1s::ContentBlock>,
    input: InputMessage,
    generation: u64,
    cancellation: CancellationToken,
}

pub(super) async fn enqueue(
    server: &Arc<Server>,
    link: Arc<Link>,
    peer: Arc<Peer>,
    session: Arc<Live>,
    params: s::PromptRequest,
    responder: acp2::Responder<s::PromptResponse>,
) {
    if session.closed.load(Ordering::Acquire) {
        let _ = responder.respond_with_error(session_not_found(&session.acp_id));
        return;
    }
    // Receipt reads may yield. Serialize admission preparation as well as the
    // worker so later requests cannot overtake an earlier key lookup.
    let (gate, generation, cancellation) = link.with_state(&session.acp_id, |state| {
        (
            state.enqueue_gate.clone(),
            state.cancel_generation,
            state.prompt_cancellation.clone(),
        )
    });
    let _enqueue = gate.lock().await;
    if cancellation.is_cancelled() {
        let _ = responder.respond_with_error(agent_client_protocol::Error::request_cancelled());
        return;
    }
    let keyed = params.idempotency_key.is_some();
    let id = match &params.idempotency_key {
        None => MessageId::default(),
        Some(key) => match IdempotencyKey::new(key.as_str()) {
            Ok(key) => key.message_id(session.host.session().session_id()),
            Err(error) => {
                let _ = responder.respond_with_error(invalid_params(error.to_string()));
                return;
            }
        },
    };
    if keyed {
        match already_inserted(&link, &session, id).await {
            Ok(true) => {
                let _ = responder.respond(s::PromptResponse::new(id.to_string()));
                return;
            }
            Ok(false) => {}
            Err(error) => {
                let _ = responder.respond_with_error(error);
                return;
            }
        }
    }
    let blocks = match prompt_blocks(&params.prompt) {
        Ok(blocks) => blocks,
        Err(error) => {
            let _ = responder.respond_with_error(error);
            return;
        }
    };
    // Before the echo, which would keep what the host refuses, such as a key
    // typed into the chat.
    if let Some(reason) = session.host.reject_prompt(&protocol::prompt_text(&blocks)) {
        let _ = responder.respond_with_error(invalid_params(reason));
        return;
    }
    let input = match turn::prompt_input(session.host.as_ref(), &blocks) {
        Ok(input) => input,
        Err(error) => {
            let _ = responder.respond_with_error(invalid_params(error.to_string()));
            return;
        }
    };
    let start = link.with_state(&session.acp_id, |state| {
        if session.closed.load(Ordering::Acquire) {
            let _ = responder.respond_with_error(session_not_found(&session.acp_id));
            return false;
        }
        if state.cancel_generation != generation {
            let _ = responder.respond_with_error(agent_client_protocol::Error::request_cancelled());
            return false;
        }
        // Bound both held submissions and concurrent retries of one submission.
        if state.prompts.len() >= 64
            || state
                .prompt_responses
                .get(&(id, state.cancel_generation))
                .is_some_and(|r| r.len() >= 64)
        {
            let _ = responder.respond_with_error(internal_error("prompt queue capacity reached"));
            return false;
        }
        if let Some(responses) = state
            .prompt_responses
            .get_mut(&(id, state.cancel_generation))
        {
            responses.push(responder);
            return false;
        }
        state
            .prompt_responses
            .insert((id, state.cancel_generation), vec![responder]);
        state.prompts.push_back(PendingPrompt {
            id,
            keyed,
            content: params.prompt,
            blocks,
            input,
            generation: state.cancel_generation,
            cancellation: state.prompt_cancellation.clone(),
        });
        let start = !state.prompt_worker;
        state.prompt_worker = true;
        start
    });
    if start {
        let server = server.clone();
        tokio::spawn(async move {
            loop {
                let pending = link.with_state(&session.acp_id, |state| {
                    let pending = state.prompts.pop_front();
                    if pending.is_none() {
                        state.prompt_worker = false;
                        state.worker_done.notify_waiters();
                    }
                    pending
                });
                let Some(pending) = pending else {
                    break;
                };
                let _turn = session.turn_lock.lock().await;
                process(&server, &link, &peer, &session, pending).await;
            }
        });
    }
}

async fn already_inserted(
    link: &Link,
    session: &Live,
    id: MessageId,
) -> Result<bool, agent_client_protocol::Error> {
    if link.with_state(&session.acp_id, |state| {
        state.command_messages.contains(&id)
    }) {
        return Ok(true);
    }
    if !session.host.keeps_admissions() {
        return Ok(false);
    }
    session
        .host
        .session()
        .admission(id)
        .await
        .map(|admission| admission.is_some())
        .map_err(|error| internal_error(error.to_string()))
}

async fn process(
    server: &Arc<Server>,
    link: &Link,
    peer: &Arc<Peer>,
    session: &Arc<Live>,
    pending: PendingPrompt,
) {
    let generation = pending.generation;
    let cancelled = || {
        session.closed.load(Ordering::Acquire)
            || link.with_state(&session.acp_id, |state| {
                state.cancel_generation != generation
            })
    };
    if cancelled() {
        link.answer_prompt(
            &session.acp_id,
            pending.id,
            pending.generation,
            Err(agent_client_protocol::Error::request_cancelled()),
        );
        return;
    }
    if pending.keyed {
        // A program using the session can accept this identity while it is held. The
        // enqueue-time lookup cannot authorize another echo or observation.
        match already_inserted(link, session, pending.id).await {
            Ok(false) => {}
            accepted => {
                link.answer_prompt(
                    &session.acp_id,
                    pending.id,
                    pending.generation,
                    accepted.map(|_| ()),
                );
                return;
            }
        }
    }
    // Admission can start work immediately, including permission asks.
    // Establish foreground state before any of those updates can arrive.
    peer.work_started(&session.acp_id).await;
    if cancelled() {
        link.answer_prompt(
            &session.acp_id,
            pending.id,
            pending.generation,
            Err(agent_client_protocol::Error::request_cancelled()),
        );
        peer.work_finished(&session.acp_id, StopReason::Cancelled)
            .await;
        return;
    }
    // Only a message for the model is accepted into the session's log.
    // A session that holds prompts must not accept one: acceptance can start
    // the turn.
    let admits = session.host.keeps_admissions()
        && !session.host.holds_prompts()
        && turn::parse_command(session, &pending.blocks).is_none_or(|call| {
            session
                .known_commands()
                .iter()
                .any(|command| command.name == call.name && command.kind == CommandKind::Prompt)
        });
    let mut admitted = None;
    if admits {
        // Follow the session first: its turn can start with the insertion.
        let watch = Watch::start(session.host.as_ref()).await;
        let accepted = tokio::select! {
            biased;
            _ = pending.cancellation.cancelled() => {
                // Dropping local preparation prevents an uncommitted insert.
                // If the authority committed just before cancellation, retain
                // its successful acknowledgement and cancel the admitted work.
                match session.host.session().admission(pending.id).await {
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => Err(agent_client_protocol::Error::request_cancelled()),
                    Err(error) => Err(internal_error(error.to_string())),
                }
            }
            accepted = session.host.admit(pending.id, pending.input.clone()) => {
                match accepted {
                    Ok(_) => Ok(()),
                    Err(error) => match session.host.session().admission(pending.id).await {
                        // Another connection may have committed the same key.
                        Ok(Some(_)) => Ok(()),
                        Ok(None) => Err(internal_error(error.to_string())),
                        Err(read_error) => Err(internal_error(read_error.to_string())),
                    },
                }
            }
        };
        if let Err(error) = accepted {
            let stop = if error.code == agent_client_protocol::ErrorCode::REQUEST_CANCELLED {
                StopReason::Cancelled
            } else {
                link.failed(&session.acp_id, error_text(&error));
                StopReason::EndTurn
            };
            link.answer_prompt(&session.acp_id, pending.id, pending.generation, Err(error));
            peer.work_finished(&session.acp_id, stop).await;
            return;
        }
        admitted = Some(Admitted {
            id: pending.id,
            watch,
        });
    } else if pending.keyed
        && let Err(error) =
            link.with_state(&session.acp_id, |state| state.remember_command(pending.id))
    {
        link.failed(&session.acp_id, error_text(&error));
        link.answer_prompt(&session.acp_id, pending.id, pending.generation, Err(error));
        peer.work_finished(&session.acp_id, StopReason::EndTurn)
            .await;
        return;
    }
    // Insertion is now authoritative (or lives only here, for a command).
    link.user_message(&session.acp_id, &pending.id.to_string(), pending.content);
    link.answer_prompt(&session.acp_id, pending.id, pending.generation, Ok(()));
    let stop = if cancelled() {
        if admits && let Ok(Some(admission)) = session.host.session().admission(pending.id).await {
            let _ = admission.cancel(uuid::Uuid::new_v4()).await;
            let _ = admission.wait().await;
        }
        StopReason::Cancelled
    } else {
        let work = turn::run_prompt(
            server,
            peer,
            session,
            &pending.blocks,
            pending.input,
            admitted,
        );
        tokio::pin!(work);
        let cancel_admission = async {
            pending.cancellation.cancelled().await;
            if admits
                && let Ok(Some(admission)) = session.host.session().admission(pending.id).await
            {
                let _ = admission.cancel(uuid::Uuid::new_v4()).await;
            }
        };
        tokio::select! {
            biased;
            _ = cancel_admission => {
                // Also covers cancellation before the observer arms its
                // cancel channel. The session's receipt is authoritative.
                session.trigger_cancel();
                let _ = work.await;
                StopReason::Cancelled
            }
            stop = &mut work => stop,
        }
    };
    // Keep the turn lock until the final state is on the wire. Close and the
    // next queued prompt cannot overtake the cancelled/idle boundary.
    peer.work_finished(&session.acp_id, stop).await;
}

impl Link {
    fn answer_prompt(
        &self,
        session: &str,
        id: MessageId,
        generation: u64,
        result: Result<(), agent_client_protocol::Error>,
    ) {
        let responses = self.with_state(session, |state| {
            state
                .prompt_responses
                .remove(&(id, generation))
                .unwrap_or_default()
        });
        for response in responses {
            let _ = match &result {
                Ok(()) => response.respond(s::PromptResponse::new(id.to_string())),
                Err(error) => response.respond_with_error(error.clone()),
            };
        }
    }

    pub(in crate::acp) fn cancel_pending(&self, session: &str) {
        let queued = {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(state) = sessions.get_mut(session) else {
                return;
            };
            state.cancel_generation += 1;
            state.prompt_cancellation.cancel();
            state.prompt_cancellation = CancellationToken::new();
            state
                .prompts
                .drain(..)
                .map(|pending| (pending.id, pending.generation))
                .collect::<Vec<_>>()
        };
        for (id, generation) in queued {
            self.answer_prompt(
                session,
                id,
                generation,
                Err(agent_client_protocol::Error::request_cancelled()),
            );
        }
    }
}

/// What went wrong, without the name of the error code.
fn error_text(error: &agent_client_protocol::Error) -> String {
    match &error.data {
        Some(serde_json::Value::String(text)) => text.clone(),
        _ => error.message.clone(),
    }
}
