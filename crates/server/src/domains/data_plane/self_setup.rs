//! A person's changes to how an agent works for them (`self_setup`): the call
//! the injected capability's tools make (`injected/self_setup.rs`).
//!
//! Decisions:
//! - The agent is the session's own and the person is the one recorded for the
//!   turn (`runtime_invocations`), so a Slack member without a console account
//!   can do this too; the call names neither (THREAT[TM-AGENT-017]).
//! - A change needs the person to be there and to be the only one in the
//!   conversation: a card or a message in a shared channel must not change
//!   what one of its members gets in private. Their schedules run as them but
//!   change nothing (THREAT[TM-AGENT-043]).
//! - Nothing here writes the agent (`personal`, `agent_triggers::personal`),
//!   so no right to manage it is needed.
//! - A schedule speaks in the person's direct messages with the agent. Outside
//!   a channel it keeps a session of its own that belongs to them.

use super::calls::Answer;
use super::personal::{self, PersonalSetup};
use crate::domains::agent_triggers::personal as schedules;
use crate::domains::agent_triggers::record::ScheduleTriggerTarget;
use crate::domains::common::{CommandError, Ctx};
use crate::storage::{AgentRow, AgentTriggerRow, SessionRow};
use everruns_capabilities::capabilities::self_setup::{Operation, SelfSetupLimits};
use everruns_contracts::typed_id::{ActorId, SessionId};
use everruns_internal_protocol::proto::command_error::Kind;
use serde_json::{Value, json};

/// Characters a person's instructions may take.
const MAX_INSTRUCTIONS: usize = 8_000;

fn refused(kind: Kind, message: impl Into<String>) -> Answer {
    Answer::Error {
        kind: kind as i32,
        message: message.into(),
    }
}

/// Answer one self-setup call.
pub async fn answer(ctx: &Ctx, params: &Value) -> anyhow::Result<Answer> {
    let Some(operation) = params["operation"].as_str().and_then(Operation::parse) else {
        return Ok(refused(Kind::BadRequest, "Unknown self-setup operation"));
    };
    let Some(session) = params["session_id"]
        .as_str()
        .and_then(|id| SessionId::parse(id).ok())
    else {
        return Ok(refused(Kind::BadRequest, "Invalid session_id"));
    };
    let message = params["input_message_id"]
        .as_str()
        .and_then(super::calls::input_message);
    let outcome = match Setup::load(ctx, session, message.map(|id| id.uuid())).await {
        Ok(setup) => setup.run(operation, &params["arguments"]).await,
        Err(error) => Err(error),
    };
    Ok(match outcome {
        Ok(value) => Answer::Value(value),
        Err(error) => {
            let error = crate::worker_link::grpc::command_error_to_proto(error);
            Answer::Error {
                kind: error.kind,
                message: error.message,
            }
        }
    })
}

fn required<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, CommandError> {
    arguments[key]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CommandError::bad_request(format!("`{key}` is required")))
}

struct Setup<'a> {
    ctx: &'a Ctx,
    session: SessionRow,
    agent: AgentRow,
    limits: SelfSetupLimits,
    /// Whose setup this is, or why nobody's can change in this turn.
    person: Result<ActorId, &'static str>,
    unattended: bool,
}

impl<'a> Setup<'a> {
    async fn load(
        ctx: &'a Ctx,
        session: SessionId,
        message: Option<uuid::Uuid>,
    ) -> Result<Self, CommandError> {
        let (db, org) = (&ctx.db, ctx.org_id());
        let session = db
            .get_session(org, session)
            .await?
            .ok_or_else(|| CommandError::not_found("Session"))?;
        let agent = match session.agent_id {
            Some(agent) => db.get_agent(org, agent).await?,
            None => None,
        }
        .filter(|agent| agent.status == "active")
        .ok_or_else(|| CommandError::not_found_msg("This conversation has no agent to set up"))?;
        let limits = personal::limits(db, agent.id.uuid())
            .await?
            .ok_or_else(|| CommandError::forbidden("This agent cannot be set up in chat"))?;
        let person = personal::alone_with(db, org, session.id, message).await?;
        let unattended = match message {
            Some(message) => {
                db.runtime_invocation_unattended(session.id, message)
                    .await?
            }
            None => false,
        };
        Ok(Self {
            ctx,
            session,
            agent,
            limits,
            person,
            unattended,
        })
    }

    async fn run(&self, operation: Operation, arguments: &Value) -> Result<Value, CommandError> {
        if operation == Operation::View {
            return self.view().await;
        }
        let person = self.person.map_err(CommandError::forbidden)?;
        if self.unattended {
            return Err(CommandError::forbidden(
                "A schedule started this run or fired during it, so nothing can be changed in it. Tell the person what you would change; they can ask again in a new message.",
            ));
        }
        match operation {
            Operation::View => self.view().await,
            Operation::SaveSchedule => self.save_schedule(person, arguments).await,
            Operation::DeleteSchedule => {
                let name = required(arguments, "name")?;
                if !schedules::delete(self.ctx, &self.agent, person, name).await? {
                    return Err(CommandError::not_found_msg(format!(
                        "This person has no schedule named `{name}`"
                    )));
                }
                Ok(json!({ "deleted": name }))
            }
            Operation::SetCapability => self.set_capability(person, arguments).await,
            Operation::EditInstructions => self.edit_instructions(person, arguments).await,
        }
    }

    async fn setup(&self, person: ActorId) -> Result<PersonalSetup, CommandError> {
        Ok(personal::load(
            &self.ctx.db,
            self.ctx.org_id(),
            self.agent.id.uuid(),
            person,
        )
        .await?)
    }

    /// Store the change and give it to this conversation from its next turn.
    /// Their other ones pick it up with their next message.
    async fn save(&self, person: ActorId, setup: &PersonalSetup) -> Result<(), CommandError> {
        let (db, org) = (&self.ctx.db, self.ctx.org_id());
        if !personal::save(db, org, self.agent.id.uuid(), person, setup).await? {
            return Err(CommandError::conflict(
                "The setup changed at the same time. Read it with get_my_setup and try again.",
            ));
        }
        let cp = super::ControlPlane::from_env(db.clone());
        let agent = Some(self.agent.id.uuid());
        if let Err(error) = personal::ensure_applied(&cp, org, self.session.id, agent).await {
            // Saved: the next message applies it, or fails and says so.
            tracing::warn!(session_id = %self.session.id, %error, "a personal setup waits for the next message");
        }
        Ok(())
    }

    async fn base(&self) -> Result<Vec<String>, CommandError> {
        Ok(crate::domains::agents::queries::get_capabilities(
            &self.ctx.db,
            self.ctx.org_id(),
            self.agent.id.uuid(),
        )
        .await?
        .iter()
        .map(|capability| capability.capability_id().to_string())
        .collect())
    }

    async fn view(&self) -> Result<Value, CommandError> {
        let mut view = json!({
            "name": self.agent.display_name.as_deref().unwrap_or(&self.agent.name),
            "capabilities": self.base().await?,
        });
        match self.person {
            Err(why) => view["this_person"] = json!({ "unavailable": why }),
            Ok(person) => {
                let setup = self.setup(person).await?;
                let schedules: Vec<Value> = schedules::list(self.ctx, &self.agent, person)
                    .await?
                    .iter()
                    .map(schedule_view)
                    .collect();
                view["this_person"] = json!({
                    "instructions": setup.instructions,
                    "capabilities": setup.capabilities,
                    "schedules": schedules,
                });
            }
        }
        Ok(view)
    }

    async fn save_schedule(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        let wanted = schedules::Wanted {
            name: required(arguments, "name")?.to_string(),
            cron: required(arguments, "cron")?.to_string(),
            timezone: required(arguments, "timezone")?.to_string(),
            message: required(arguments, "message")?.to_string(),
            enabled: arguments["enabled"].as_bool().unwrap_or(true),
        };
        let target = self.direct_messages().await?;
        let row = schedules::save(self.ctx, &self.agent, person, wanted, target).await?;
        Ok(json!({ "saved": schedule_view(&row) }))
    }

    /// The person's Slack direct messages with the agent, which this session
    /// answers in; `None` for a session no channel opened.
    async fn direct_messages(&self) -> Result<Option<ScheduleTriggerTarget>, CommandError> {
        if self.session.channel_id.is_none() {
            return Ok(None);
        }
        let db = &self.ctx.db;
        for (channel, key) in db
            .channel_bindings_for_session(self.session.id.uuid())
            .await?
        {
            if !key.starts_with("slack:user:") {
                continue;
            }
            let Some(row) = db.get_ingress_channel_by_id(channel).await? else {
                continue;
            };
            if let Some(target) = crate::domains::agent_triggers::schedule_target(
                self.ctx,
                &self.agent,
                &row.channel_public_id,
                &key,
            )
            .await
            {
                return Ok(Some(target));
            }
        }
        Err(CommandError::bad_request(
            "Schedules can be set only in the person's direct messages with you in Slack. Ask them to write to you there.",
        ))
    }

    async fn set_capability(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        let id = required(arguments, "capability")?;
        let enabled = arguments["enabled"]
            .as_bool()
            .ok_or_else(|| CommandError::bad_request("`enabled` is required"))?;
        // The owner's list again: the tool's copy is what the turn began with.
        if !self.limits.capabilities.iter().any(|allowed| allowed == id) {
            return Err(CommandError::forbidden(format!(
                "People cannot turn `{id}` on for this agent"
            )));
        }
        if self.base().await?.iter().any(|base| base == id) {
            return Err(CommandError::conflict(format!(
                "`{id}` is part of the agent for everyone, so it stays on"
            )));
        }
        let mut setup = self.setup(person).await?;
        let on = setup.capabilities.iter().any(|have| have == id);
        if on == enabled {
            return Ok(json!({ "capability": id, "enabled": enabled, "changed": false }));
        }
        if enabled {
            let added = [everruns_contracts::CapabilityRef::new(id)];
            crate::domains::capabilities::validation::validate_capability_refs(
                &self.ctx.db,
                self.ctx.org_id(),
                &added,
            )
            .await?;
            setup.capabilities.push(id.to_string());
        } else {
            setup.capabilities.retain(|have| have != id);
        }
        self.save(person, &setup).await?;
        Ok(json!({
            "capability": id,
            "enabled": enabled,
            "changed": true,
            "applies_from": "your next turn",
        }))
    }

    async fn edit_instructions(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        if !self.limits.instructions {
            return Err(CommandError::forbidden(
                "People cannot add instructions to this agent",
            ));
        }
        let mut setup = self.setup(person).await?;
        setup.instructions = edited_instructions(
            &setup.instructions,
            arguments["replace"]
                .as_str()
                .filter(|text| !text.is_empty()),
            arguments["text"].as_str().unwrap_or_default(),
        )
        .map_err(CommandError::bad_request)?;
        if setup.instructions.chars().count() > MAX_INSTRUCTIONS {
            return Err(CommandError::bad_request(format!(
                "That makes the instructions longer than {MAX_INSTRUCTIONS} characters. Shorten them, or keep facts in memory."
            )));
        }
        self.save(person, &setup).await?;
        Ok(json!({
            "instructions": setup.instructions,
            "applies_from": "your next turn",
        }))
    }
}

/// `current` with `replace` swapped for `text`, or `text` added at its end.
fn edited_instructions(
    current: &str,
    replace: Option<&str>,
    text: &str,
) -> Result<String, &'static str> {
    match replace {
        Some(old) => match current.matches(old).count() {
            0 => Err(
                "`replace` is not in the instructions this person added. Read them with get_my_setup.",
            ),
            1 => Ok(current.replacen(old, text, 1)),
            _ => Err("`replace` occurs more than once. Give a longer piece of text."),
        },
        None if text.trim().is_empty() => Err("Give the `text` to add"),
        None if current.trim().is_empty() => Ok(text.trim().to_string()),
        None => Ok(format!("{}\n\n{}", current.trim_end(), text.trim())),
    }
}

fn schedule_view(row: &AgentTriggerRow) -> Value {
    let config = schedules::config(row);
    let config = config.as_ref();
    json!({
        "name": row.package_name,
        "cron": config.map(|config| &config.cron_expression),
        "timezone": config.map(|config| &config.timezone),
        "message": config.map(|config| &config.message),
        "enabled": row.enabled,
        "speaks_in": match config.and_then(|config| config.target.as_ref()) {
            Some(_) => "your Slack direct messages with them",
            None => "a session of its own",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_change_one_place_or_grow() {
        assert_eq!(
            edited_instructions("Be brief.\n", None, "Answer in Ukrainian.").unwrap(),
            "Be brief.\n\nAnswer in Ukrainian."
        );
        assert_eq!(
            edited_instructions("Be brief. Use lists.", Some("Use lists."), "Use prose.").unwrap(),
            "Be brief. Use prose."
        );
        assert!(edited_instructions("a a", Some("a"), "b").is_err());
        assert!(edited_instructions("a", Some("z"), "b").is_err());
        assert!(edited_instructions("a", None, "  ").is_err());
    }
}
