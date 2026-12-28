//! Schedule triggers of pushed agents: a namespace agent whose definition
//! declares `triggers.<name>` with `type = "schedule"` runs on its cron with
//! no controller involved.
//!
//! Decisions:
//! - The directory shard fires them. It holds every namespace's agents, so
//!   one leader sees every trigger, and the cost of a tick follows the number
//!   of triggers, not of sessions. The sessions a fire creates are placed
//!   like any other (least loaded shard).
//! - What has fired is replicated state: the namespace's group keeps one mark
//!   per trigger (`group.rs`, [`Mark`]), the scheduled time it last fired and
//!   the schedule it fired on. A new leader reads it and goes on. Marks are
//!   protocol 6 ([`PROTOCOL`]), so triggers start firing once the directory
//!   shard finalizes it.
//! - A fire is idempotent, so a retry after a lost reply or a leader change
//!   does nothing twice. `session_per_invocation` (the default) creates a
//!   session whose id derives from (namespace, agent, trigger, scheduled
//!   time); `shared_session` keeps one session per trigger, by a fixed id,
//!   and each fire's message id derives from the scheduled time. The mark is
//!   committed after the fire.
//! - A trigger first seen (pushed, enabled, or its cron or timezone changed)
//!   is armed at the current time: it never fires for a time before it
//!   existed. A leader that was down, or a namespace that was closed, fires
//!   the latest missed time once on recovery, not a burst.
//! - A closed or deleted namespace fires nothing; its marks stay, so opening
//!   it again fires the latest missed time once.
//! - Only `schedule` triggers run here. A webhook, GitHub or MCP event
//!   trigger needs an ingress agentd does not have; the controller keeps
//!   those, and a definition may carry them for it. `channel` and `target`
//!   name a controller's conversations, so agentd ignores them; a fire's
//!   replies stay in its session, on the stream. A saved-script run
//!   (`script`) is refused at push.
//! - Fires go through the install's own create and send paths, so a fired
//!   session is an ordinary namespace session, labelled
//!   `agentd.trigger=<name>` beside `agentd.agent`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use everruns_contracts::message_origin::{MessageOrigin, MessageOriginKind};
use everruns_contracts::typed_id::{MessageId, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gateway::Gateway;
use crate::state::{Command, Response};

/// The label a fired session carries: the trigger's name.
pub const TRIGGER_LABEL: &str = "agentd.trigger";
/// The shard protocol whose voters decode trigger marks.
pub(crate) const PROTOCOL: u32 = 6;
/// How often the directory shard's leader looks for due triggers.
const TICK: Duration = Duration::from_secs(1);
/// How long one fire may take before the pass moves on (it is retried).
const FIRE_TIMEOUT: Duration = Duration::from_secs(30);
/// The most scheduled times walked to find the latest missed one.
const CATCH_UP_STEPS: usize = 100_000;

/// What the group keeps per trigger, by [`key`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mark {
    /// The scheduled time it last fired at, or was armed at (unix ms).
    pub at_ms: i64,
    /// The schedule that time belongs to ([`ScheduleTrigger::spec`]): a
    /// changed cron or timezone arms the trigger again.
    pub spec: String,
}

/// A trigger's mark key in its namespace: `<agent>/<trigger>`.
pub fn key(agent: &str, trigger: &str) -> String {
    format!("{agent}/{trigger}")
}

/// One enabled schedule trigger, as a definition declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleTrigger {
    pub name: String,
    pub cron: String,
    pub timezone: chrono_tz::Tz,
    pub shared: bool,
    pub message: String,
}

impl ScheduleTrigger {
    /// The schedule, for [`Mark::spec`].
    pub fn spec(&self) -> String {
        format!("{}|{}", self.cron, self.timezone.name())
    }

    /// The latest scheduled time after `after_ms` and at most `now_ms`.
    pub fn latest_due(&self, after_ms: i64, now_ms: i64) -> Option<i64> {
        let schedule =
            everruns_contracts::runtime::session_schedule::parse_session_cron(&self.cron).ok()?;
        let after = self
            .timezone
            .from_utc_datetime(&DateTime::<Utc>::from_timestamp_millis(after_ms)?.naive_utc());
        schedule
            .after(&after)
            .take(CATCH_UP_STEPS)
            .map(|t| t.timestamp_millis())
            .take_while(|t| *t <= now_ms)
            .last()
    }
}

/// The enabled schedule triggers of `definition` (a pushed package), or why
/// one cannot run. Other trigger types are left to the controller.
pub fn schedule_triggers(definition: &Value) -> Result<Vec<ScheduleTrigger>, String> {
    let Some(triggers) = definition.get("triggers").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (name, trigger) in triggers {
        if trigger.get("type").and_then(Value::as_str) != Some("schedule")
            || trigger.get("enabled").and_then(Value::as_bool) == Some(false)
        {
            continue;
        }
        let refuse = |why: String| format!("trigger {name:?}: {why}");
        if !crate::install::valid_name(name) {
            return Err(refuse(
                "names are letters, digits, `-`, `_`, `.`, at most 128".into(),
            ));
        }
        let config = trigger.get("config").cloned().unwrap_or_default();
        let text = |field: &str| config.get(field).and_then(Value::as_str);
        if config.get("script").is_some_and(|s| !s.is_null()) {
            return Err(refuse(
                "saved-script runs need a controller; give it a `message` instead".into(),
            ));
        }
        let cron = text("cron_expression")
            .ok_or_else(|| refuse("config.cron_expression is required".into()))?;
        everruns_contracts::runtime::session_schedule::parse_session_cron(cron).map_err(refuse)?;
        let timezone = text("timezone")
            .unwrap_or("UTC")
            .parse::<chrono_tz::Tz>()
            .map_err(|_| refuse(format!("{:?} is not an IANA timezone", text("timezone"))))?;
        let shared = match text("session_mode").unwrap_or("session_per_invocation") {
            "session_per_invocation" | "ephemeral" => false,
            "shared_session" | "endpoint" => true,
            other => {
                return Err(refuse(format!(
                    "session_mode {other:?}: agentd runs `session_per_invocation` or `shared_session`"
                )));
            }
        };
        let message = text("message")
            .filter(|m| !m.trim().is_empty())
            .ok_or_else(|| refuse("config.message is required".into()))?;
        found.push(ScheduleTrigger {
            name: name.clone(),
            cron: cron.to_owned(),
            timezone,
            shared,
            message: message.to_owned(),
        });
    }
    Ok(found)
}

/// A uuid fixed by `parts`, the same on every node.
fn derived(parts: &str) -> uuid::Uuid {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, parts.as_bytes())
}

/// The session a fire runs in: per scheduled time, or one per trigger.
pub fn session_id(
    namespace: &str,
    agent: &str,
    trigger: &ScheduleTrigger,
    at_ms: i64,
) -> SessionId {
    let name = &trigger.name;
    SessionId::from_uuid(if trigger.shared {
        derived(&format!("agentd-trigger:{namespace}:{agent}:{name}"))
    } else {
        derived(&format!(
            "agentd-trigger:{namespace}:{agent}:{name}:{at_ms}"
        ))
    })
}

/// The message a fire admits.
pub fn message_id(session: SessionId, trigger: &ScheduleTrigger, at_ms: i64) -> MessageId {
    let key = derived(&format!("agentd-trigger-fire:{}:{at_ms}", trigger.name));
    crate::gateway_input::client_message_id(session, key)
}

/// One namespace's work for a pass: what fires, and the marks to commit.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// (agent, trigger, scheduled time) to fire, then mark.
    pub fire: Vec<(String, ScheduleTrigger, i64)>,
    /// Marks to commit now: triggers armed for the first time.
    pub arm: BTreeMap<String, Mark>,
    /// Marks of triggers that no longer run.
    pub forget: Vec<String>,
}

/// What `config`'s triggers owe at `now_ms`.
pub fn plan(config: &crate::control::OrgConfig, now_ms: i64) -> Plan {
    let marks = config
        .group
        .as_ref()
        .map(|g| &g.trigger_marks)
        .cloned()
        .unwrap_or_default();
    let mut plan = Plan::default();
    let mut live = BTreeSet::new();
    for (agent, definition) in &config.agents {
        // A definition was checked at push; one that fails now (pushed by a
        // build that did not check) is skipped, not fired half-read.
        let Ok(triggers) = schedule_triggers(&definition.package) else {
            continue;
        };
        for trigger in triggers {
            let key = key(agent, &trigger.name);
            live.insert(key.clone());
            let spec = trigger.spec();
            match marks.get(&key) {
                Some(mark) if mark.spec == spec => {
                    if let Some(at) = trigger.latest_due(mark.at_ms, now_ms) {
                        plan.fire.push((agent.clone(), trigger, at));
                    }
                }
                _ => {
                    plan.arm.insert(
                        key,
                        Mark {
                            at_ms: now_ms,
                            spec,
                        },
                    );
                }
            }
        }
    }
    plan.forget = marks.into_keys().filter(|k| !live.contains(k)).collect();
    plan
}

/// The leader of the directory shard fires due triggers, once a second.
pub(crate) async fn trigger_loop(node: Arc<crate::node::Node>) {
    let busy = Arc::new(AtomicBool::new(false));
    let mut waiting = false;
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let Some(gateway) = node.gateway.get().cloned() else {
            continue;
        };
        if !node.is_leader()
            || gateway.directory_shard().ok() != Some(node.cfg.shard)
            || gateway.install().is_none()
        {
            continue;
        }
        // Marks need protocol 6; until every voter decodes them, nothing
        // fires (a fire whose mark cannot commit would repeat every tick).
        if node.shared.state.read().active_protocol_version() < PROTOCOL {
            if !waiting {
                waiting = true;
                tracing::info!(
                    "schedule triggers wait for shard protocol {PROTOCOL}: finalized on its own once every member runs this build, or with POST /v1/shards/{{shard}}/protocol/finalize"
                );
            }
            continue;
        }
        waiting = false;
        let now = crate::node::now_ms();
        let plans: Vec<(String, Plan)> = {
            let state = node.shared.state.read();
            state
                .orgs
                .orgs
                .iter()
                .filter(|(_, config)| !config.stopped())
                .map(|(org, config)| (org.clone(), plan(config, now)))
                .filter(|(_, p)| *p != Plan::default())
                .collect()
        };
        // One pass at a time: a slow create must not start the same fire
        // again on the next tick.
        if plans.is_empty() || busy.swap(true, Ordering::AcqRel) {
            continue;
        }
        let busy = busy.clone();
        tokio::spawn(async move {
            for (namespace, plan) in plans {
                run(&gateway, &namespace, plan).await;
            }
            busy.store(false, Ordering::Release);
        });
    }
}

async fn run(gateway: &Gateway, namespace: &str, plan: Plan) {
    let mut set = plan.arm;
    for (agent, trigger, at_ms) in plan.fire {
        let fired = tokio::time::timeout(
            FIRE_TIMEOUT,
            fire(gateway, namespace, &agent, &trigger, at_ms),
        )
        .await;
        match fired {
            Ok(Ok(session)) => {
                tracing::info!(namespace, agent, trigger = %trigger.name, %session, at_ms, "trigger fired");
            }
            // A refusal (the agent's definition no longer creates, the
            // session was deleted) would fail every retry: the time is
            // passed over, and the trigger waits for its next one.
            Ok(Err((status, reason))) if status.is_client_error() => {
                tracing::warn!(namespace, agent, trigger = %trigger.name, at_ms, %status, reason, "trigger fire refused; skipped");
            }
            Ok(Err((status, reason))) => {
                tracing::warn!(namespace, agent, trigger = %trigger.name, at_ms, %status, reason, "trigger fire failed; retried");
                continue;
            }
            Err(_) => {
                tracing::warn!(namespace, agent, trigger = %trigger.name, at_ms, "trigger fire timed out; retried");
                continue;
            }
        }
        set.insert(
            key(&agent, &trigger.name),
            Mark {
                at_ms,
                spec: trigger.spec(),
            },
        );
    }
    if set.is_empty() && plan.forget.is_empty() {
        return;
    }
    let command = Command::Group {
        org: namespace.to_owned(),
        change: crate::group::GroupOp::Triggers {
            set,
            forget: plan.forget,
        },
        now_ms: crate::node::now_ms(),
    };
    let proposed = match gateway.directory_shard() {
        Ok(directory) => gateway.propose(directory, &command).await,
        Err(error) => Err(error),
    };
    match proposed {
        Ok(Response::Ok) => {}
        Ok(other) => tracing::warn!(namespace, ?other, "trigger marks not committed"),
        Err((status, reason)) => {
            tracing::warn!(namespace, %status, reason, "trigger marks not committed")
        }
    }
}

/// Fire `trigger` for its time `at_ms`: create its session (a no-op when it
/// exists) and admit its message (a no-op when admitted).
async fn fire(
    gateway: &Gateway,
    namespace: &str,
    agent: &str,
    trigger: &ScheduleTrigger,
    at_ms: i64,
) -> Result<SessionId, (axum::http::StatusCode, String)> {
    let install = gateway.install().ok_or((
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "this gateway runs no install".to_owned(),
    ))?;
    let session = session_id(namespace, agent, trigger, at_ms);
    let body = crate::install::CreateBody {
        agent_id: Some(agent.to_owned()),
        labels: BTreeMap::from([(TRIGGER_LABEL.to_owned(), trigger.name.clone())]),
        id: Some(session),
        ..Default::default()
    };
    install.create_labelled(gateway, namespace, body).await?;
    let origin = MessageOrigin::new(MessageOriginKind::AgentTrigger)
        .with_source_id(key(agent, &trigger.name))
        .with_name(&trigger.name);
    let message = crate::api::MessageBody {
        text: trigger.message.clone(),
        parts: Vec::new(),
        id: message_id(session, trigger, at_ms),
        origin: Some(origin),
        metadata: None,
        external_actor: None,
        sender: None,
        controls: None,
    };
    gateway.admit_message(session, message).await?;
    Ok(session)
}

#[cfg(test)]
mod tests;
