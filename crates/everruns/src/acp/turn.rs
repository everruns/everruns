//! One prompt from start to stop: commands, the turn itself, its events and
//! its end.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use everruns_core::events::Event;
use everruns_core::{ContentPart, EventData, ImageContentPart};
use serde_json::{Value, json};
use std::collections::HashSet;
use tokio::sync::oneshot;

use super::bridge::Translator;
use super::client::Peer;
use super::commands::{CommandCall, CommandKind};
use super::feed::{EventFeed, FeedItem};
use super::host::{AcpSession, HostError, TurnRequest, arguments_missing};
use super::protocol::{
    self, ContentBlock, SessionUpdate, StopReason, ToolCall, ToolCallStatus, ToolCallUpdate,
    ToolCallUpdateFields, ToolKind,
};
use super::server::{self, Live, Server};
use crate::{CancellationToken, InputMessage, MessageId, Turn, TurnId};

/// How often the prompt loop looks whether the turn ended, in case its last
/// event was read already.
const TURN_POLL_INTERVAL: Duration = Duration::from_millis(150);

/// Largest total size of the images in one prompt.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

pub(super) fn prompt_input(
    session: &dyn AcpSession,
    blocks: &[ContentBlock],
) -> Result<InputMessage, HostError> {
    let images = prompt_images(blocks, MAX_IMAGE_BYTES)?;
    Ok(session.prompt_input(protocol::prompt_model_text(blocks), images))
}

fn prompt_images(
    blocks: &[ContentBlock],
    max_total_bytes: usize,
) -> Result<Vec<ContentPart>, HostError> {
    let mut remaining = max_total_bytes;
    let mut parts = Vec::new();
    for block in blocks {
        let ContentBlock::Image(image) = block else {
            continue;
        };
        let bytes = image_bytes(&image.data, &image.mime_type, remaining)?;
        remaining -= bytes;
        parts.push(ContentPart::Image(ImageContentPart::from_base64(
            image.data.clone(),
            image.mime_type.clone(),
        )));
    }
    Ok(parts)
}

/// Check an inline image and return its decoded size.
fn image_bytes(data: &str, media_type: &str, max_bytes: usize) -> Result<usize, HostError> {
    if !IMAGE_TYPES.contains(&media_type) {
        return Err(format!("unsupported image media type `{media_type}`").into());
    }
    // Refuse a large image before the decoder reserves memory for it. Padding
    // makes this estimate up to two bytes too high, so check again after.
    if data.len() > max_bytes.div_ceil(3).saturating_mul(4) {
        return Err(format!("encoded image exceeds the {max_bytes}-byte limit").into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| format!("invalid base64 image data: {error}"))?
        .len();
    if bytes == 0 {
        return Err("image is empty".into());
    }
    if bytes > max_bytes {
        return Err(format!("image is {bytes} bytes (max {max_bytes})").into());
    }
    Ok(bytes)
}

/// A message accepted before its turn is followed: where to read events from.
pub(super) struct Admitted {
    pub id: MessageId,
    pub watch: Watch,
}

/// Events of a session from one moment on. Start it *before* the message that
/// causes them, so that none are missed.
pub(super) struct Watch {
    live: Box<dyn EventFeed>,
    log: LogStart,
}

/// Where a turn's events begin in the log.
#[derive(Clone, Copy)]
struct LogStart {
    position: u64,
    /// Begin at this message instead, when it was there before the watch.
    message: Option<MessageId>,
}

impl Watch {
    pub(super) async fn start(session: &dyn AcpSession) -> Self {
        Self {
            live: session.watch_events().await,
            log: LogStart {
                position: session.log_position().await,
                message: None,
            },
        }
    }

    /// From a message that is in the log already, and may have its turn there
    /// too.
    pub(super) async fn from_message(session: &dyn AcpSession, id: MessageId) -> Self {
        Self {
            live: session.watch_events().await,
            log: LogStart {
                position: 0,
                message: Some(id),
            },
        }
    }
}

/// Run one client prompt to its stop reason. The caller holds the session's
/// turn lock. v1 answers `session/prompt` with the result, v2 reports it with
/// `idle`.
pub(super) async fn run_prompt(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    session: &Arc<Live>,
    blocks: &[ContentBlock],
    input: InputMessage,
    admitted: Option<Admitted>,
) -> StopReason {
    if session.closed.load(Ordering::Acquire) {
        return StopReason::Cancelled;
    }
    for text in session.host.before_prompt().await {
        session.notice(peer, text);
    }
    // An admitted message is in the log already, so it is not a command.
    let command = if admitted.is_none() {
        parse_command(session, blocks)
    } else {
        None
    };
    let held = command.is_none()
        && admitted.is_none()
        && session
            .host
            .hold_prompt(&input, &server.client(peer, session))
            .await;
    let stop = match command {
        Some(command) => run_command(server, peer, session, command).await,
        None if held => StopReason::EndTurn,
        None => run(peer, session, input, admitted).await,
    };
    server::emit_changes(peer, session).await;
    stop
}

pub(super) fn parse_command(session: &Live, blocks: &[ContentBlock]) -> Option<CommandCall> {
    session
        .host
        .parse_command(&protocol::prompt_text(blocks), &session.known_commands())
}

async fn run_command(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    session: &Arc<Live>,
    call: CommandCall,
) -> StopReason {
    let client = server.client(peer, session);
    if session.host.handle_command(&call, &client).await {
        return StopReason::EndTurn;
    }
    if let Some(input) = session.host.command_prompt(&call).await {
        server::refresh_commands(peer, session).await;
        return run(peer, session, input, None).await;
    }
    let CommandCall {
        name,
        arguments,
        title,
    } = call;
    let Some(command) = session
        .known_commands()
        .into_iter()
        .find(|command| command.name == name)
    else {
        client.say(format!("unknown command: /{name}"));
        return StopReason::EndTurn;
    };
    if let Some(needed) = arguments_missing(&command.arguments, &arguments) {
        client.say(format!("/{name} requires: {needed}"));
        return StopReason::EndTurn;
    }
    let given = (!arguments.is_empty()).then_some(arguments.as_str());
    if command.kind == CommandKind::Prompt {
        let text = given.map_or_else(|| format!("/{name}"), |given| format!("/{name} {given}"));
        let input = session.host.prompt_input(text, Vec::new());
        return run(peer, session, input, None).await;
    }

    let call_id = client.next_call_id();
    client.update(SessionUpdate::ToolCall(
        ToolCall::new(call_id.clone(), title)
            .kind(ToolKind::Execute)
            .status(ToolCallStatus::InProgress)
            .raw_input(json!({ "command": name, "arguments": given, "source": "system" })),
    ));
    let (status, message, raw_output) = match session.host.run_command(&name, given).await {
        Ok(output) => {
            let (status, prefix) = if output.success {
                (ToolCallStatus::Completed, "")
            } else {
                (ToolCallStatus::Failed, "error: ")
            };
            (
                status,
                format!("{prefix}{}", output.message),
                json!({
                    "success": output.success,
                    "message": output.message,
                    "error_code": output.error_code,
                    "error_fields": Value::Null,
                }),
            )
        }
        Err(error) => (
            ToolCallStatus::Failed,
            format!("/{name} failed: {error}"),
            json!({ "success": false, "message": error.to_string() }),
        ),
    };
    client.update(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
        call_id,
        ToolCallUpdateFields::new()
            .status(status)
            .content(vec![protocol::content(message)])
            .raw_output(raw_output),
    )));
    server::refresh_commands(peer, session).await;
    if session.host.command_changes_all_sessions(&name) {
        client.refresh_config_options().await;
    } else {
        server::emit_config_options(peer, session).await;
    }
    StopReason::EndTurn
}

/// Drive one message to a stop reason, and once more when the provider's
/// connection broke off. Honours `session/cancel`.
pub(super) async fn run(
    peer: &Arc<Peer>,
    session: &Arc<Live>,
    mut input: InputMessage,
    mut admitted: Option<Admitted>,
) -> StopReason {
    let mut cancel = session.arm_cancel();
    let mut continued = false;
    loop {
        let ended = run_once(peer, session, input, admitted.take(), &mut cancel).await;
        let Some((turn, failure)) = ended.turn else {
            return ended.stop;
        };
        if !continued && interrupted_by_provider(&turn) {
            continued = true;
            input = session.host.continuation_input(CONTINUE_AFTER_INTERRUPTION);
            continue;
        }
        session.host.turn_finished(&turn).await;
        if !turn.success {
            peer.failed(
                &session.acp_id,
                failure.unwrap_or_else(|| "Agent work failed".to_string()),
            );
        }
        return ended.stop;
    }
}

struct Ended {
    stop: StopReason,
    /// The turn and, when it failed, one line on why.
    turn: Option<(Turn, Option<String>)>,
}

impl Ended {
    fn without_turn(stop: StopReason) -> Self {
        Self { stop, turn: None }
    }
}

async fn run_once(
    peer: &Arc<Peer>,
    session: &Arc<Live>,
    mut input: InputMessage,
    admitted: Option<Admitted>,
    cancel: &mut oneshot::Receiver<()>,
) -> Ended {
    let host = &session.host;
    let acp_id = session.acp_id.as_str();
    let (admission, mut watch) = match admitted {
        Some(admitted) => (Some(admitted.id), admitted.watch),
        None => (None, Watch::start(host.as_ref()).await),
    };
    let mut scope = TurnScope::new(&mut input, admission);
    // Set when the turn said something about its settings, so the client's
    // selectors show what is in force now.
    let changed_settings = Arc::new(AtomicBool::new(false));
    let turn = tokio::spawn({
        let peer = peer.clone();
        let session = session.clone();
        let changed_settings = changed_settings.clone();
        let cancellation = scope.cancellation.clone();
        async move {
            let say = |text: String| {
                changed_settings.store(true, Ordering::SeqCst);
                session.notice(&peer, text);
            };
            let request = TurnRequest {
                input,
                admission,
                cancellation,
            };
            session.host.run_turn(request, &say).await
        }
    });

    let mut translator = Translator::new(host.turn_text());
    let mut children_at = tokio::time::Instant::now();
    let mut poll = tokio::time::interval(TURN_POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let started = tokio::time::Instant::now();
    let mut next_progress = started + Duration::from_secs(60);
    let mut cancelled = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut *cancel => {
                cancelled = true;
                if let Err(error) = scope.cancel(host.as_ref()).await {
                    tracing::warn!(error = %error.with_causes(), "acp: the turn did not acknowledge its cancellation");
                }
                break;
            }
            item = watch.live.next() => match item {
                FeedItem::Event(event) => {
                    if scope.accepts(host.as_ref(), &event).await {
                        forward(peer, session, &mut translator, &event);
                    }
                }
                FeedItem::Lagged => {
                    // Catch up from the log and follow from here.
                    watch.live = host.watch_events().await;
                    drain(peer, session, watch.log, &mut scope, &mut translator).await;
                }
                FeedItem::Closed => break,
            },
            _ = poll.tick() => {
                let now=tokio::time::Instant::now();
                if now>=children_at {
                    session.refresh_children(peer,false).await;
                    children_at=now+Duration::from_secs(1);
                }
                if now>=next_progress {
                    next_progress=now+Duration::from_secs(60);
                    if session.view.features.editor && host.show_progress() && let Some(progress)=translator.progress(started.elapsed().as_secs()) {
                        session.notice(peer,progress);
                    }
                }

                if turn.is_finished() {
                    break;
                }
            }
        }
    }

    if cancelled {
        drain(peer, session, watch.log, &mut scope, &mut translator).await;
        // Answer only after the cancellation is complete.
        let _ = turn.await;
        host.turn_cancelled().await;
        finish_updates(peer, session).await;
        return Ended::without_turn(StopReason::Cancelled);
    }
    // A closed feed can end the loop before the turn does.
    let outcome = turn.await;
    // Send what arrived between the last poll and the end. The translator
    // skips events it has seen.
    drain(peer, session, watch.log, &mut scope, &mut translator).await;
    finish_updates(peer, session).await;
    if changed_settings.load(Ordering::SeqCst) {
        server::emit_config_options(peer, session).await;
    }
    if let Some(notice) = host.take_notice() {
        session.notice(peer, notice);
    }
    match outcome {
        Ok(Ok(turn)) => {
            let failure = turn
                .error
                .as_deref()
                .filter(|_| !turn.success)
                .map(|error| {
                    if let Some(summary) = translator.text.explains(error) {
                        return summary;
                    }
                    let failure = host.failure(error);
                    for message in failure.messages {
                        peer.say(acp_id, message);
                    }
                    failure.summary
                });
            Ended {
                stop: StopReason::EndTurn,
                turn: Some((turn, failure)),
            }
        }
        Ok(Err(error)) => {
            peer.failed(acp_id, format!("Agent work failed: {error}"));
            peer.say(acp_id, format!("turn failed: {error}"));
            Ended::without_turn(StopReason::EndTurn)
        }
        Err(_) => Ended::without_turn(StopReason::Cancelled),
    }
}

const CONTINUE_AFTER_INTERRUPTION: &str = "The provider connection was interrupted during the previous model step. Continue the current task from the durable conversation state. Do not repeat completed tool calls or settled work.";

fn interrupted_by_provider(turn: &Turn) -> bool {
    !turn.success
        && turn.error.as_deref().is_some_and(|error| {
            let error = error.to_ascii_lowercase();
            error.contains("provider stream stall")
                // A body can fail after harmless SSE metadata, past the point
                // where the driver reconnects by itself. Continue the durable
                // turn, never repeat settled tool calls.
                || error.ends_with("stream error: transport error: error decoding response body")
        })
}

/// Forward the persisted events the live feed did not deliver.
async fn drain(
    peer: &Arc<Peer>,
    session: &Live,
    log: LogStart,
    scope: &mut TurnScope,
    translator: &mut Translator,
) {
    let events = match session.host.events_since(log.position).await {
        Ok(events) => events,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "acp: could not read the turn's events");
            return;
        }
    };
    let start = log.message.map_or(0, |id| {
        events
            .iter()
            .position(|event| {
                matches!(&event.data, EventData::InputMessage(input) if input.message.id == id)
            })
            .unwrap_or(events.len())
    });
    for event in &events[start..] {
        if scope.accepts(session.host.as_ref(), event).await {
            forward(peer, session, translator, event);
        }
    }
    // The cursor anchor is in the same durable batch. Avoid fetching the
    // entire conversation again for every prompt.
    session.announce_cursors(peer, false, &events[start..]);
}

/// Send one event's updates. A v2 link also sees the event itself before and
/// after them, for what v1 has no update for (terminal output, diffs, usage,
/// message replacement).
pub(super) fn forward(peer: &Peer, session: &Live, translator: &mut Translator, event: &Event) {
    let acp_id = &session.acp_id;
    if translator.has_seen(event) {
        return;
    }
    translator.terminal_updates = peer.shows_terminals();
    peer.before_event(acp_id, event);
    if let Some((used, size)) = session.host.context_usage(event) {
        peer.session_update(
            acp_id,
            SessionUpdate::UsageUpdate(agent_client_protocol::v1::schema::UsageUpdate::new(
                used, size,
            )),
        );
    }
    if let Some(update) = session.view.activity(event) {
        peer.session_update(acp_id, update);
    }
    for mut update in translator.on_event(event) {
        session.view.enrich(&mut update);
        peer.session_update(acp_id, update);
    }
    peer.after_event(acp_id, event);
}

/// Marks the message of a turn this connection runs.
const RUN_METADATA: &str = "acp.run";

/// Tells the events of one prompt from those of other turns of the same
/// session, which another program or the engine may have started.
struct TurnScope {
    run: String,
    cancellation: CancellationToken,
    admission: Option<MessageId>,
    inputs: HashSet<MessageId>,
    turns: HashSet<TurnId>,
}

impl TurnScope {
    fn new(input: &mut InputMessage, admission: Option<MessageId>) -> Self {
        let run = MessageId::new().to_string();
        input
            .metadata
            .get_or_insert_default()
            .insert(RUN_METADATA.into(), json!(run));
        Self {
            run,
            cancellation: CancellationToken::new(),
            admission,
            inputs: admission.into_iter().collect(),
            turns: HashSet::new(),
        }
    }

    async fn accepts(&mut self, host: &dyn AcpSession, event: &Event) -> bool {
        let session = host.session();
        if event.session_id != session.session_id() {
            return false;
        }
        if let EventData::InputMessage(input) = &event.data {
            let message = &input.message;
            let mine = self.admission == Some(message.id)
                || message
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.get(RUN_METADATA))
                    .and_then(Value::as_str)
                    == Some(self.run.as_str());
            if mine {
                self.inputs.insert(message.id);
                self.turns.extend(event.context.turn_id);
            }
            return mine;
        }
        let Some(turn) = event.context.turn_id else {
            return true;
        };
        if self.turns.contains(&turn) {
            return true;
        }
        let started_by = event.context.input_message_id;
        if started_by.is_some_and(|input| self.inputs.contains(&input)) {
            self.turns.insert(turn);
            return true;
        }
        // A message accepted while another turn ran joins that turn.
        if !host.keeps_admissions() {
            return false;
        }
        for input in &self.inputs {
            if let Ok(Some(admission)) = session.admission(*input).await
                && let Ok(Some(assignment)) = admission.assignment().await
                && assignment.turn_id == turn
            {
                self.turns.insert(turn);
                return true;
            }
        }
        false
    }

    async fn cancel(&self, host: &dyn AcpSession) -> Result<(), HostError> {
        self.cancellation.cancel();
        if let Some(id) = self.admission
            && let Some(admission) = host.session().admission(id).await?
        {
            admission.cancel(uuid::Uuid::new_v4()).await?;
            admission.wait().await?;
        }
        Ok(())
    }
}

async fn finish_updates(peer: &Peer, session: &Live) {
    if let Some(update) = session.view.finish_turn() {
        peer.session_update(&session.acp_id, update);
    }

    session.refresh_children(peer, false).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::ImageContent;

    #[test]
    fn images_are_checked_against_one_limit_for_the_whole_prompt() {
        let image = |data: &str, kind: &str| ContentBlock::Image(ImageContent::new(data, kind));
        let two = [image("aGk=", "image/png"), image("aGk=", "image/png")];
        assert_eq!(prompt_images(&two, 4).unwrap().len(), 2);
        let error = prompt_images(&two, 3).unwrap_err().to_string();
        assert!(error.contains("max 1"), "{error}");
        let error = prompt_images(&[image("aGk=", "image/tiff")], 9).unwrap_err();
        assert!(error.to_string().contains("image/tiff"));
        assert!(prompt_images(&[image("%%", "image/png")], 9).is_err());
        assert!(prompt_images(&[image("", "image/png")], 9).is_err());
    }

    fn failed(error: &str) -> Turn {
        everruns_core::host::TurnResult {
            response: String::new(),
            iterations: 1,
            tool_calls_count: 0,
            success: false,
            error: Some(error.to_string()),
            stop_reason: everruns_contracts::turn::TurnStopReason::Error,
            turn_id: everruns_contracts::typed_id::TurnId::new(),
        }
        .into()
    }

    #[test]
    fn only_a_broken_provider_connection_continues_the_turn() {
        for error in [
            "LLM error: provider stream stall: no tokens for 120s",
            "LLM error: Stream error: Transport error: error decoding response body",
        ] {
            assert!(interrupted_by_provider(&failed(error)), "{error}");
        }
        for error in [
            "permanent provider error",
            "Stream error: Parser error: invalid SSE frame",
            "Failed to parse event: error decoding response body",
            "Invalid provider credentials",
            "Provider quota exhausted",
        ] {
            assert!(!interrupted_by_provider(&failed(error)), "{error}");
        }
    }
}
