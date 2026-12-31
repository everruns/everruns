//! Trigger event pipeline: the one path every event source takes into a run.
//!
//! Design decision: sources (the durable scheduler, webhook ingress, GitHub App
//! deliveries, MCP events later) only authenticate and normalize what they
//! receive into a [`TriggerEvent`]. Everything after that is shared and lives
//! here, so each source gets the same guarantees:
//!
//! 1. **Filter** against the trigger's conditions and, with `changes_only`,
//!    against the last value seen for the event's subject. A miss is recorded
//!    as a `filtered` delivery and starts nothing.
//! 2. **Deduplicate** on the source's event id. The delivery row claims the id
//!    under a partial unique index, so a redelivered event is recorded as a
//!    `duplicate` instead of a second run, even across concurrent requests.
//!    Before that, outside events pass the trigger's limits (`limits`): a
//!    subject that ran within the cooldown is `coalesced`, and an hourly
//!    ceiling or a spent budget `skipped`.
//! 3. **Route to a session**: shared, per invocation, or per subject
//!    (`per_thread` keyed on the event's subject, e.g. one session per pull
//!    request).
//! 4. **Dispatch** the rendered message on the agent's harness as the agent's
//!    own identity, and record the outcome.
//!
//! Delivery history is retained for 90 days, independently of the bounded
//! page size, so a busy trigger does not erase yesterday's evidence.

use super::commands::{
    AgentTriggerInvocationResult, dispatch_trigger_message, emit_agent_trigger_audit_event,
    find_or_create_trigger_session, resolve_trigger_execution_context,
};
use crate::domains::agent_channels::invocation::{render_message_template, template_lookup};
use crate::domains::agent_triggers::record::{TriggerDeliveryStatus, TriggerEventFilter};
use crate::domains::common::CommandError;
use crate::domains::messages::MessageService;
use crate::domains::sessions::SessionService;
use crate::storage::AgentRow;
use crate::storage::AgentTriggerRow;
use crate::storage::StorageBackend;
use crate::storage::agent_trigger_deliveries::CreateAgentTriggerDeliveryRow;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::channel::SessionBinding;
use serde_json::Value;
use std::sync::Arc;

/// Maximum deliveries returned per history page.
pub const DELIVERY_PAGE_LIMIT: i64 = 200;

/// Subjects whose last value a `changes_only` trigger remembers; the least
/// recently updated are forgotten first.
pub const SUBJECT_VALUE_LIMIT: i64 = 500;

/// Longest event id or subject we store; longer values are truncated.
const MAX_EVENT_FIELD_LEN: usize = 512;

/// A normalized event, as handed to the pipeline by a source.
#[derive(Debug, Clone)]
pub struct TriggerEvent {
    pub requested_by: Option<uuid::Uuid>,
    /// The person on the source who caused the event, when it names one
    /// (a GitHub sender), recorded on the delivery.
    pub sender: Option<TriggerSender>,
    /// Source name recorded on the delivery (`schedule`, `webhook`, `github`,
    /// `mcp_event`, or `manual` for an event fired by hand).
    pub source: &'static str,
    /// Idempotency key from the source, if it has one.
    pub event_id: Option<String>,
    /// Source event type, if it has one (e.g. `pull_request.opened`).
    pub event_type: Option<String>,
    /// What the event is about (e.g. `owner/repo#12`); keys `per_thread` sessions.
    pub subject: Option<String>,
    /// Template and filter context. The pipeline adds an `event` object with
    /// the fields above before filtering and rendering.
    pub context: Value,
}

/// The person on an event's source who caused it.
#[derive(Debug, Clone)]
pub struct TriggerSender {
    /// Their end-user identity in the org.
    pub actor_id: everruns_contracts::typed_id::ActorId,
    /// Their relationship to what the event is about (GitHub's
    /// `author_association`), when the source states it.
    pub association: Option<String>,
}

/// How one trigger should handle an event.
pub struct TriggerEventRoute<'a> {
    pub trigger: &'a AgentTriggerRow,
    pub agent: &'a AgentRow,
    pub message_template: &'a str,
    pub session_mode: SessionBinding,
    pub filter: Option<&'a TriggerEventFilter>,
    pub session_source: crate::domains::sessions::record::SessionSource,
    /// Saved script the event runs instead of asking the model.
    pub script: Option<&'a everruns_contracts::runtime::saved_scripts::ScriptRun>,
    /// Question a decision model answers before the agent wakes
    /// (`wake_check`).
    pub wake_if: Option<&'a everruns_contracts::runtime::wake_check::WakeIf>,
    /// A channel conversation the run speaks in instead of a session of the
    /// trigger's own (schedule triggers with a target).
    pub channel: Option<ChannelRun<'a>>,
}

/// A run in one of the agent's channel conversations, and what it needs.
#[derive(Clone, Copy)]
pub struct ChannelRun<'a> {
    pub target: &'a super::record::ScheduleTriggerTarget,
    pub channels: Option<&'a crate::channels::host::ServerChannels>,
    pub encryption: Option<&'a Arc<crate::storage::EncryptionService>>,
}

/// The channel host an event source runs on, for triggers that speak in one
/// of the agent's channel conversations. Sources without one (tests, older
/// call sites) pass [`ChannelHost::NONE`]; a targeted trigger then fails its
/// run with a clear error instead of silently starting a session of its own.
#[derive(Clone, Copy, Default)]
pub struct ChannelHost<'a> {
    pub channels: Option<&'a crate::channels::host::ServerChannels>,
    pub encryption: Option<&'a Arc<crate::storage::EncryptionService>>,
}

impl<'a> ChannelHost<'a> {
    pub const NONE: ChannelHost<'static> = ChannelHost {
        channels: None,
        encryption: None,
    };

    /// The channel run for a trigger's `target`, if it has one.
    pub fn run_in(
        self,
        target: Option<&'a super::record::ScheduleTriggerTarget>,
    ) -> Option<ChannelRun<'a>> {
        target.map(|target| ChannelRun {
            target,
            channels: self.channels,
            encryption: self.encryption,
        })
    }
}

/// Result of handing one event to one trigger.
#[derive(Debug, Clone)]
pub enum TriggerEventOutcome {
    Dispatched(AgentTriggerInvocationResult),
    /// The event missed the filter; `reason` is the first condition it missed.
    Filtered {
        reason: String,
    },
    Duplicate,
    /// A ceiling or a budget held the event; nothing started.
    Skipped {
        reason: String,
    },
    /// The event's subject ran within the cooldown; nothing started.
    Coalesced {
        reason: String,
    },
}

/// Run one event through filter, dedupe, session routing and dispatch.
pub async fn dispatch_trigger_event(
    db: &Arc<StorageBackend>,
    session_service: &SessionService,
    message_service: &MessageService,
    route: TriggerEventRoute<'_>,
    mut event: TriggerEvent,
    request_id: Option<String>,
) -> Result<TriggerEventOutcome, CommandError> {
    event.event_id = clean_field(event.event_id);
    event.subject = clean_field(event.subject);
    event.event_type = clean_field(event.event_type);
    if let Value::Object(map) = &mut event.context {
        map.insert(
            "event".to_string(),
            serde_json::json!({
                "source": event.source,
                "id": event.event_id,
                "type": event.event_type,
                "subject": event.subject,
            }),
        );
    }

    let trigger = route.trigger;
    let new_row =
        |status: TriggerDeliveryStatus, reason: Option<String>| CreateAgentTriggerDeliveryRow {
            org_id: trigger.org_id,
            requested_by: event.requested_by,
            trigger_id: trigger.id,
            source: event.source.to_string(),
            event_id: event.event_id.clone(),
            event_type: event.event_type.clone(),
            subject: event.subject.clone(),
            status: status.as_str().to_string(),
            reason,
            sender_actor_id: event.sender.as_ref().map(|s| s.actor_id.uuid()),
            sender_association: event.sender.as_ref().and_then(|s| s.association.clone()),
        };

    let change = match route.filter.and_then(|filter| filter.changes_only.as_ref()) {
        Some(changes_only) => Some(observe_change(db, trigger, &changes_only.path, &event).await?),
        None => None,
    };
    let miss = route
        .filter
        .and_then(|filter| filter_miss(filter, &event.context))
        .or_else(|| change.as_ref().and_then(ObservedChange::miss));

    if let Some(reason) = miss {
        let claimed = db
            .record_agent_trigger_delivery(new_row(
                TriggerDeliveryStatus::Filtered,
                Some(reason.clone()),
            ))
            .await?;
        if claimed.is_none() {
            record_duplicate(db, new_row(TriggerDeliveryStatus::Duplicate, None)).await?;
            return Ok(TriggerEventOutcome::Duplicate);
        }
        // A claimed event updates the record even when a condition filtered
        // it, so the next event compares against what really happened last.
        if let Some(change) = &change {
            change.record(db, trigger).await?;
        }
        prune(db, trigger).await;
        return Ok(TriggerEventOutcome::Filtered { reason });
    }

    // Limits on outside events (`limits`): a held event is recorded with its
    // reason and does not update a `changes_only` record, so the next event
    // still reads as the change it is.
    let held = match super::limits::check(db, trigger, route.agent, &event).await {
        super::limits::Gate::Pass => None,
        super::limits::Gate::Coalesce(reason) => Some((TriggerDeliveryStatus::Coalesced, reason)),
        super::limits::Gate::Skip(reason) => Some((TriggerDeliveryStatus::Skipped, reason)),
    };
    if let Some((status, reason)) = held {
        db.record_agent_trigger_delivery(new_row(status, Some(reason.clone())))
            .await?;
        prune(db, trigger).await;
        return Ok(match status {
            TriggerDeliveryStatus::Coalesced => TriggerEventOutcome::Coalesced { reason },
            _ => TriggerEventOutcome::Skipped { reason },
        });
    }

    let Some(delivery) = db
        .record_agent_trigger_delivery(new_row(TriggerDeliveryStatus::Dispatched, None))
        .await?
    else {
        record_duplicate(db, new_row(TriggerDeliveryStatus::Duplicate, None)).await?;
        return Ok(TriggerEventOutcome::Duplicate);
    };
    if let Some(change) = &change {
        change.record(db, trigger).await?;
    }

    let result = run(
        db,
        session_service,
        message_service,
        &route,
        &event,
        delivery.id,
        request_id,
    )
    .await;
    let (status, reason, session_id) = match &result {
        Ok(result) => (
            TriggerDeliveryStatus::Dispatched,
            None,
            Some(result.session_id.uuid()),
        ),
        Err(error) => {
            // A failed run releases its event id so the source can retry; put
            // the previous value back so the retry still reads as a change.
            if let Some(change) = &change {
                change.restore(db, trigger).await;
            }
            (
                TriggerDeliveryStatus::Failed,
                Some(failure_reason(error, trigger.id)),
                None,
            )
        }
    };
    let input_message_id = result
        .as_ref()
        .ok()
        .and_then(|r| r.input_message_id)
        .map(|id| id.uuid());
    if result.is_err()
        && route.channel.is_some()
        && let Err(error) = db.end_trigger_hand_off(delivery.id).await
    {
        tracing::warn!(error = %error.with_causes(), delivery_id = %delivery.id, "failed run may still be handed off");
    }
    if let Err(error) = db
        .finish_agent_trigger_delivery(
            delivery.id,
            status.as_str(),
            reason.as_deref(),
            session_id,
            input_message_id,
        )
        .await
    {
        tracing::warn!(error = %error.with_causes(), delivery_id = %delivery.id, "failed to record trigger delivery outcome");
    }
    prune(db, trigger).await;
    result.map(TriggerEventOutcome::Dispatched)
}

async fn run(
    db: &Arc<StorageBackend>,
    session_service: &SessionService,
    message_service: &MessageService,
    route: &TriggerEventRoute<'_>,
    event: &TriggerEvent,
    delivery: uuid::Uuid,
    request_id: Option<String>,
) -> Result<AgentTriggerInvocationResult, CommandError> {
    let rendered_message = render_message_template(route.message_template, &event.context);
    if rendered_message.trim().is_empty() {
        return Err(CommandError::bad_request(
            "Rendered invocation message is empty",
        ));
    }
    let script = route
        .script
        .map(|run| super::script_target::rendered(run, &event.context));
    let trigger = route.trigger;
    let agent = route.agent;
    let check = super::wake_check::check(script.clone(), route.wake_if, route.channel.is_some());
    if let Some(channel) = route.channel.as_ref().filter(|_| check.is_none()) {
        let (session_id, created_session) = super::channel_target::run(
            db,
            channel,
            agent,
            trigger.id,
            rendered_message,
            request_id,
            None,
            trigger.owner_actor_id,
        )
        .await?;
        return Ok(AgentTriggerInvocationResult {
            input_message_id: None,
            session_id,
            created_session,
        });
    }
    // A checked event for a conversation waits on its delivery; the check runs
    // in a session of its own (`wake_check::hand_off` posts it).
    let session_mode = if route.channel.is_some() {
        db.hold_trigger_hand_off(delivery, &rendered_message)
            .await?;
        SessionBinding::Ephemeral
    } else {
        route.session_mode
    };
    let before_model = match (&check, &script) {
        (Some(check), _) => check.metadata(),
        (None, Some(script)) => script.metadata(),
        (None, None) => None,
    };
    let execution_context =
        resolve_trigger_execution_context(db, trigger.org_id, agent, trigger).await?;
    let (session_id, created_session) = find_or_create_trigger_session(
        db,
        session_service,
        trigger.org_id,
        agent,
        &execution_context,
        TriggerSessionRoute {
            trigger_id: trigger.id,
            session_mode,
            subject: event.subject.as_deref(),
            source: route.session_source,
        },
    )
    .await?;
    let input_message_id = dispatch_trigger_message(
        message_service,
        trigger.org_id,
        agent,
        trigger.id,
        &trigger.trigger_type,
        session_id,
        execution_context.harness_id,
        execution_context.owner_principal_id,
        rendered_message,
        before_model,
        request_id,
        trigger.owner_actor_id,
    )
    .await?;
    emit_agent_trigger_audit_event(
        Arc::clone(db),
        trigger.org_id,
        agent,
        trigger.id,
        session_id,
        execution_context.owner_principal_id,
        created_session,
    );
    Ok(AgentTriggerInvocationResult {
        input_message_id,
        session_id,
        created_session,
    })
}

/// One event's value at a trigger's `changes_only` path, beside the value last
/// recorded for the same subject.
struct ObservedChange {
    path: String,
    subject: String,
    value: Option<Value>,
    previous: Option<Value>,
}

async fn observe_change(
    db: &Arc<StorageBackend>,
    trigger: &AgentTriggerRow,
    path: &str,
    event: &TriggerEvent,
) -> Result<ObservedChange, CommandError> {
    let subject = event.subject.clone().unwrap_or_default();
    let value = template_lookup(&event.context, path)
        .filter(|value| !value.is_null())
        .cloned();
    let previous = match &value {
        Some(_) => {
            db.get_agent_trigger_subject_value(trigger.id, path, &subject)
                .await?
        }
        None => None,
    };
    Ok(ObservedChange {
        path: path.to_string(),
        subject,
        value,
        previous,
    })
}

impl ObservedChange {
    fn miss(&self) -> Option<String> {
        change_miss(&self.path, self.value.as_ref(), self.previous.as_ref())
    }

    async fn record(
        &self,
        db: &Arc<StorageBackend>,
        trigger: &AgentTriggerRow,
    ) -> Result<(), CommandError> {
        let Some(value) = &self.value else {
            return Ok(());
        };
        db.set_agent_trigger_subject_value(trigger.id, &self.path, &self.subject, value)
            .await?;
        if let Err(error) = db
            .prune_agent_trigger_subject_values(trigger.id, SUBJECT_VALUE_LIMIT)
            .await
        {
            tracing::warn!(error = %error.with_causes(), trigger_id = %trigger.id, "failed to prune trigger subject values");
        }
        Ok(())
    }

    async fn restore(&self, db: &Arc<StorageBackend>, trigger: &AgentTriggerRow) {
        if self.value.is_none() {
            return;
        }
        let result = match &self.previous {
            Some(previous) => {
                db.set_agent_trigger_subject_value(trigger.id, &self.path, &self.subject, previous)
                    .await
            }
            None => {
                db.delete_agent_trigger_subject_value(trigger.id, &self.path, &self.subject)
                    .await
            }
        };
        if let Err(error) = result {
            tracing::warn!(error = %error.with_causes(), trigger_id = %trigger.id, "failed to restore trigger subject value");
        }
    }
}

/// Why an event does not count as a change, or `None` when it does. No value
/// (a cancelled CI run has no outcome) and a subject's first value both miss.
use everruns_core::triggers::change_miss;

async fn record_duplicate(
    db: &Arc<StorageBackend>,
    row: CreateAgentTriggerDeliveryRow,
) -> Result<(), CommandError> {
    db.record_agent_trigger_delivery(row).await?;
    Ok(())
}

pub(super) async fn prune(db: &Arc<StorageBackend>, trigger: &AgentTriggerRow) {
    if let Err(error) = db
        .database()
        .prune_agent_trigger_delivery_history(trigger.id, 90)
        .await
    {
        tracing::warn!(error = %error.with_causes(), trigger_id = %trigger.id, "failed to prune trigger deliveries");
    }
}

pub use everruns_core::triggers::filter_miss;

fn clean_field(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| truncate(&value, MAX_EVENT_FIELD_LEN))
}

/// The reason a failed delivery records, which org members can read.
///
/// THREAT[TM-TRIGGER-006]: an internal error stays internal. The delivery gets a
/// reference id and the server log gets the details under that id; caller
/// errors (bad request, not found, forbidden, ...) are recorded as they are.
pub(super) fn failure_reason(
    error: &CommandError,
    trigger_id: everruns_contracts::typed_id::TriggerId,
) -> String {
    if let crate::domains::common::CommandErrorKind::Internal(inner) = &error.kind {
        let reference = uuid::Uuid::now_v7();
        tracing::error!(%reference, %trigger_id, error = %inner.with_causes(), "agent trigger run failed");
        return format!("Internal error (ref {reference})");
    }
    truncate(&error.to_string(), MAX_EVENT_FIELD_LEN)
}

fn truncate(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_string();
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

/// Normalize an optional template: blank means unset.
pub(super) fn optional_template(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

/// Normalize an optional filter: no conditions means unset. Every condition
/// needs a path and at least one accepted value.
pub(super) fn optional_filter(
    filter: Option<crate::domains::agent_triggers::record::TriggerEventFilter>,
) -> Result<
    Option<crate::domains::agent_triggers::record::TriggerEventFilter>,
    crate::domains::common::CommandError,
> {
    let Some(mut filter) =
        filter.filter(|filter| !filter.conditions.is_empty() || filter.changes_only.is_some())
    else {
        return Ok(None);
    };
    if let Some(changes_only) = &mut filter.changes_only {
        changes_only.path = changes_only.path.trim().to_string();
        if changes_only.path.is_empty() {
            return Err(crate::domains::common::CommandError::bad_request(
                "changes_only needs a path",
            ));
        }
    }
    if filter.conditions.len() > 20 {
        return Err(crate::domains::common::CommandError::bad_request(
            "A trigger filter may have at most 20 conditions",
        ));
    }
    for condition in &filter.conditions {
        if condition.path.trim().is_empty() || condition.any_of.is_empty() {
            return Err(crate::domains::common::CommandError::bad_request(
                "Each filter condition needs a path and at least one accepted value",
            ));
        }
    }
    Ok(Some(filter))
}

/// A trigger fires into nothing that is listening, so only the invocation-keyed
/// bindings mean anything on it, plus `per_thread` when the trigger names an
/// event subject to key the session on (one session per pull request, ticket,
/// or thread).
///
/// Before EVE-1005 this was enforced by the type system alone — triggers used
/// `InvocationSessionMode`, which simply had no `per_thread` to express. Now
/// that one `everruns_core::channel::SessionBinding` spans both worlds, the constraint has to be
/// checked rather than merely unrepresentable.
pub(super) fn validate_trigger_binding(
    binding: everruns_core::channel::SessionBinding,
    has_subject: bool,
) -> Result<(), crate::domains::common::CommandError> {
    if binding == everruns_core::channel::SessionBinding::Thread && has_subject {
        return Ok(());
    }
    if binding.is_message_keyed() {
        let hint = if binding == everruns_core::channel::SessionBinding::Thread {
            " per_thread needs a subject_template to key sessions on."
        } else {
            ""
        };
        return Err(crate::domains::common::CommandError::bad_request(format!(
            "session_mode {} is not valid for an agent trigger: a trigger has no thread, \
             conversation or requester to key a session on. Use shared_session or \
             session_per_invocation.{hint}",
            serde_json::to_string(&binding)
                .unwrap_or_default()
                .trim_matches('"')
        )));
    }
    Ok(())
}

/// Which session an event lands in.
pub(super) struct TriggerSessionRoute<'a> {
    pub(super) trigger_id: everruns_contracts::typed_id::TriggerId,
    pub(super) session_mode: everruns_core::channel::SessionBinding,
    /// Event subject; with `per_thread` it keys one session per subject.
    pub(super) subject: Option<&'a str>,
    pub(super) source: crate::domains::sessions::record::SessionSource,
}

/// Session tag for one event subject. Hashed so arbitrary source text (repo
/// names, titles) never lands in tags verbatim and the tag length is fixed.
pub(super) fn subject_session_tag(subject: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(subject.as_bytes());
    format!("agent_trigger_subject:{}", hex::encode(&digest[..16]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::agent_triggers::record::TriggerFilterCondition;
    use serde_json::json;

    fn filter(conditions: Vec<(&str, Vec<Value>)>) -> TriggerEventFilter {
        TriggerEventFilter {
            changes_only: None,
            conditions: conditions
                .into_iter()
                .map(|(path, any_of)| TriggerFilterCondition {
                    path: path.to_string(),
                    any_of,
                })
                .collect(),
        }
    }

    #[test]
    fn filter_passes_when_every_condition_matches() {
        let context = json!({"payload": {"action": "opened", "pull_request": {"draft": false}}});
        let filter = filter(vec![
            (
                "payload.action",
                vec![json!("opened"), json!("synchronize")],
            ),
            ("payload.pull_request.draft", vec![json!(false)]),
        ]);
        assert_eq!(filter_miss(&filter, &context), None);
    }

    #[test]
    fn filter_reports_the_first_failing_condition() {
        let context = json!({"payload": {"action": "labeled"}});
        let filter = filter(vec![("payload.action", vec![json!("opened")])]);
        assert_eq!(
            filter_miss(&filter, &context).as_deref(),
            Some("payload.action is labeled")
        );
    }

    #[test]
    fn filter_treats_a_missing_path_as_a_miss() {
        let filter = filter(vec![("payload.action", vec![json!("opened")])]);
        assert_eq!(
            filter_miss(&filter, &json!({})).as_deref(),
            Some("payload.action is missing")
        );
    }

    #[test]
    fn string_conditions_match_scalars() {
        let context = json!({"payload": {"number": 12, "draft": true}});
        let filter = filter(vec![
            ("payload.number", vec![json!("12")]),
            ("payload.draft", vec![json!("true")]),
        ]);
        assert_eq!(filter_miss(&filter, &context), None);
    }

    #[test]
    fn empty_filter_passes() {
        assert_eq!(
            filter_miss(&TriggerEventFilter::default(), &json!({})),
            None
        );
    }

    #[test]
    fn fields_are_trimmed_and_bounded() {
        assert_eq!(clean_field(Some("  ".to_string())), None);
        assert_eq!(clean_field(Some(" a ".to_string())).as_deref(), Some("a"));
        let long = "é".repeat(MAX_EVENT_FIELD_LEN);
        let cleaned = clean_field(Some(long)).unwrap();
        assert!(cleaned.len() <= MAX_EVENT_FIELD_LEN);
    }

    #[test]
    fn a_change_passes_and_a_repeat_or_first_value_does_not() {
        let path = "github.ci.outcome";
        assert_eq!(
            change_miss(path, Some(&json!("failure")), Some(&json!("success"))),
            None
        );
        assert_eq!(
            change_miss(path, Some(&json!("failure")), Some(&json!("failure"))).as_deref(),
            Some("github.ci.outcome is still failure")
        );
        assert_eq!(
            change_miss(path, Some(&json!("failure")), None).as_deref(),
            Some("first github.ci.outcome for this subject is failure")
        );
        assert_eq!(
            change_miss(path, None, Some(&json!("failure"))).as_deref(),
            Some("github.ci.outcome is missing")
        );
        // A number and its string form are the same value.
        assert!(change_miss("status", Some(&json!(500)), Some(&json!("500"))).is_some());
    }

    #[test]
    fn changes_only_alone_keeps_the_filter() {
        let kept = optional_filter(Some(TriggerEventFilter {
            conditions: vec![],
            changes_only: Some(crate::domains::agent_triggers::record::TriggerChangesOnly {
                path: " github.ci.outcome ".to_string(),
            }),
        }))
        .unwrap()
        .unwrap();
        assert_eq!(kept.changes_only.unwrap().path, "github.ci.outcome");
        assert!(
            optional_filter(Some(TriggerEventFilter {
                conditions: vec![],
                changes_only: Some(crate::domains::agent_triggers::record::TriggerChangesOnly {
                    path: "  ".to_string(),
                }),
            }))
            .is_err()
        );
    }
}
