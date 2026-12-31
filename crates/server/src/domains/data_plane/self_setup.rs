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
use super::personal::{self, PersonalSetup, PersonalSkill};
use crate::domains::agent_scripts::validation;
use crate::domains::agent_triggers::personal as schedules;
use crate::domains::agent_triggers::record::ScheduleTriggerTarget;
use crate::domains::common::{CommandError, Ctx};
use crate::domains::plugins::session_load;
use crate::storage::{AgentRow, AgentTriggerRow, SessionRow};
use everruns_capabilities::capabilities::self_setup::{Operation, SelfSetupLimits};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::saved_scripts::SavedScript;
use everruns_contracts::typed_id::{ActorId, SessionId};
use everruns_integrations::github::{REPOSITORIES_CAPABILITY_ID, RepositoryEntry};
use everruns_internal_protocol::proto::command_error::Kind;
use serde_json::{Value, json};

/// Characters a person's instructions may take.
const MAX_INSTRUCTIONS: usize = 8_000;
/// Skills one person may save for one agent, and what one may take.
const MAX_SKILLS: usize = 20;
const MAX_SKILL: usize = 16_000;
const MAX_SKILL_DESCRIPTION: usize = 500;
/// Scripts one person may save for one agent, and the longest one.
const MAX_SCRIPTS: usize = 20;
const MAX_SCRIPT: usize = 16_000;
/// Repositories one person may add to one agent.
const MAX_REPOSITORIES: usize = 10;
/// Plugins one person may add to one agent.
const MAX_PLUGINS: usize = 10;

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

/// The script's input schema, if it has one. Models write an empty object for
/// "none" and leave `type` out; refusing either after the person allowed the
/// call would make them allow the same script again.
fn input_schema(arguments: &Value) -> Option<Value> {
    let mut schema = arguments.get("input_schema")?.clone();
    if schema.is_null() || schema.as_object().is_some_and(|s| s.is_empty()) {
        return None;
    }
    if let Some(fields) = schema.as_object_mut() {
        fields.entry("type").or_insert_with(|| json!("object"));
    }
    Some(schema)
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
        if self.unattended && operation.changes() {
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
            Operation::ReadSkill => self.read_skill(person, arguments).await,
            Operation::SaveSkill => self.save_skill(person, arguments).await,
            Operation::DeleteSkill => self.delete_skill(person, arguments).await,
            Operation::FindPlugins => self.find_plugins(person, arguments).await,
            Operation::SetPlugin => self.set_plugin(person, arguments).await,
            Operation::ReadScript => self.read_script(person, arguments).await,
            Operation::SaveScript => self.save_script(person, arguments).await,
            Operation::DeleteScript => self.delete_script(person, arguments).await,
            Operation::SetRepository => self.set_repository(person, arguments).await,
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
            tracing::warn!(session_id = %self.session.id, error = %error.with_causes(), "a personal setup waits for the next message");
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
                let capabilities: Vec<&String> = setup
                    .capabilities
                    .iter()
                    .filter(|id| !everruns_contracts::is_plugin_capability(id))
                    .collect();
                let skills: Vec<Value> = setup
                    .skills
                    .iter()
                    .map(|skill| json!({ "name": skill.name, "description": skill.description }))
                    .collect();
                let scripts: Vec<Value> = setup
                    .scripts
                    .iter()
                    .map(|script| json!({ "name": script.name, "description": script.description }))
                    .collect();
                view["this_person"] = json!({
                    "instructions": setup.instructions,
                    "skills": skills,
                    "scripts": scripts,
                    "repositories": setup.repositories,
                    "plugins": self.plugin_names(&setup).await?,
                    "capabilities": capabilities,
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

    fn skills_allowed(&self) -> Result<(), CommandError> {
        match self.limits.skills {
            true => Ok(()),
            false => Err(CommandError::forbidden(
                "People cannot save skills for this agent",
            )),
        }
    }

    /// One of the person's skills, or `<plugin>/<skill>` from a plugin of
    /// theirs, by the name the agent's instructions list it under.
    async fn read_skill(&self, person: ActorId, arguments: &Value) -> Result<Value, CommandError> {
        let name = required(arguments, "name")?;
        let setup = self.setup(person).await?;
        let missing = || {
            CommandError::not_found_msg(format!(
                "This person has no skill named `{name}`. get_my_setup lists theirs."
            ))
        };
        let Some((plugin, skill)) = name.split_once('/') else {
            self.skills_allowed()?;
            let skill = setup.skills.iter().find(|skill| skill.name == name);
            let skill = skill.ok_or_else(missing)?;
            return Ok(json!({ "name": skill.name, "instructions": skill.instructions }));
        };
        if !self.limits.plugins {
            return Err(missing());
        }
        let plugins = personal::plugins(&self.ctx.db, self.ctx.org_id(), &setup).await?;
        let skill = plugins
            .iter()
            .filter(|install| install.name == plugin)
            .flat_map(personal::plugin_skills)
            .find(|have| have.name == skill)
            .ok_or_else(missing)?;
        let files: Vec<&str> = skill.files.iter().map(|file| file.path.as_str()).collect();
        if let Some(path) = arguments["file"].as_str().filter(|path| !path.is_empty()) {
            let file = skill.files.iter().find(|file| file.path == path);
            let file = file.ok_or_else(|| {
                CommandError::not_found_msg(format!(
                    "`{name}` has no file `{path}`. It has: {}",
                    files.join(", ")
                ))
            })?;
            return Ok(json!({ "name": name, "file": path, "content": file.content }));
        }
        Ok(json!({ "name": name, "instructions": skill.instructions, "files": files }))
    }

    async fn save_skill(&self, person: ActorId, arguments: &Value) -> Result<Value, CommandError> {
        self.skills_allowed()?;
        let skill = PersonalSkill {
            name: required(arguments, "name")?.to_string(),
            description: required(arguments, "description")?.to_string(),
            instructions: required(arguments, "instructions")?.to_string(),
        };
        everruns_core::validate_skill_name(&skill.name)
            .map_err(|errors| CommandError::bad_request(errors.join("; ")))?;
        for (what, text, limit) in [
            ("description", &skill.description, MAX_SKILL_DESCRIPTION),
            ("instructions", &skill.instructions, MAX_SKILL),
        ] {
            if text.chars().count() > limit {
                return Err(CommandError::bad_request(format!(
                    "`{what}` is longer than {limit} characters. Shorten it."
                )));
            }
        }
        let mut setup = self.setup(person).await?;
        let name = skill.name.clone();
        match setup.skills.iter().position(|have| have.name == name) {
            Some(at) => setup.skills[at] = skill,
            None if setup.skills.len() >= MAX_SKILLS => {
                return Err(CommandError::bad_request(format!(
                    "This person already has {MAX_SKILLS} skills. Delete one first."
                )));
            }
            None => setup.skills.push(skill),
        }
        self.save(person, &setup).await?;
        Ok(json!({ "saved": name, "applies_from": "your next turn" }))
    }

    async fn delete_skill(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        let name = required(arguments, "name")?;
        let mut setup = self.setup(person).await?;
        let before = setup.skills.len();
        setup.skills.retain(|skill| skill.name != name);
        if setup.skills.len() == before {
            return Err(CommandError::not_found_msg(format!(
                "This person saved no skill named `{name}`"
            )));
        }
        self.save(person, &setup).await?;
        Ok(json!({ "deleted": name }))
    }

    async fn read_script(&self, person: ActorId, arguments: &Value) -> Result<Value, CommandError> {
        let name = required(arguments, "name")?;
        let setup = self.setup(person).await?;
        let script = setup.scripts.iter().find(|script| script.name == name);
        Ok(json!(script.ok_or_else(|| no_script(name))?))
    }

    async fn save_script(&self, person: ActorId, arguments: &Value) -> Result<Value, CommandError> {
        if !self.limits.scripts {
            return Err(CommandError::forbidden(
                "People cannot save scripts for this agent",
            ));
        }
        let script = SavedScript {
            name: required(arguments, "name")?.to_string(),
            description: required(arguments, "description")?.to_string(),
            input_schema: input_schema(arguments),
            body: required(arguments, "body")?.to_string(),
        };
        validation::validate_name(&script.name)?;
        validation::validate_description(&script.description)?;
        validation::validate_body(&script.body)?;
        if script.body.chars().count() > MAX_SCRIPT {
            return Err(CommandError::bad_request(format!(
                "`body` is longer than {MAX_SCRIPT} characters. Shorten it."
            )));
        }
        // `tools scripts save` is a command of its own.
        if script.name == "save" {
            return Err(CommandError::bad_request(
                "A script cannot be named `save`. Pick another name.",
            ));
        }
        if let Some(schema) = &script.input_schema {
            validation::validate_input_schema(schema)?;
        }
        if !self.runs_scripts().await? {
            return Err(CommandError::bad_request(
                "This agent's shell runs no saved scripts: its owner has to add Shell Code Mode.",
            ));
        }
        let name = script.name.clone();
        if super::agent_scripts::of_agent(self.ctx, self.agent.id)
            .await?
            .iter()
            .any(|have| have["name"] == name.as_str())
        {
            return Err(CommandError::conflict(format!(
                "The agent has a script named `{name}` for everyone. Pick another name."
            )));
        }
        let mut setup = self.setup(person).await?;
        match setup.scripts.iter().position(|have| have.name == name) {
            Some(at) => setup.scripts[at] = script,
            None if setup.scripts.len() >= MAX_SCRIPTS => {
                return Err(CommandError::bad_request(format!(
                    "This person already has {MAX_SCRIPTS} scripts. Delete one first."
                )));
            }
            None => setup.scripts.push(script),
        }
        self.save(person, &setup).await?;
        Ok(json!({
            "saved": name,
            "run_with": format!("tools scripts {name} '{{...}}'"),
            "applies_from": "your next turn",
        }))
    }

    async fn delete_script(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        let name = required(arguments, "name")?;
        let mut setup = self.setup(person).await?;
        let before = setup.scripts.len();
        setup.scripts.retain(|script| script.name != name);
        if setup.scripts.len() == before {
            return Err(no_script(name));
        }
        self.save(person, &setup).await?;
        Ok(json!({ "deleted": name }))
    }

    async fn set_repository(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        let repo = required(arguments, "repo")?;
        let mut setup = self.setup(person).await?;
        let at = setup
            .repositories
            .iter()
            .position(|have| have.repo.eq_ignore_ascii_case(repo));
        if required(arguments, "access")? == "none" {
            let Some(at) = at else {
                return Err(CommandError::not_found_msg(format!(
                    "This person added no repository `{repo}`"
                )));
            };
            setup.repositories.remove(at);
            self.save(person, &setup).await?;
            return Ok(json!({ "removed": repo, "applies_from": "your next turn" }));
        }
        if !self.limits.repositories {
            return Err(CommandError::forbidden(
                "People cannot add repositories to this agent",
            ));
        }
        if self
            .base()
            .await?
            .iter()
            .any(|have| have == REPOSITORIES_CAPABILITY_ID)
        {
            return Err(CommandError::conflict(
                "This agent works on the repositories its owner chose",
            ));
        }
        let entry: RepositoryEntry = serde_json::from_value(json!({
            "repo": repo,
            "access": arguments["access"],
            "ref": arguments["ref"].as_str().map(str::trim).filter(|name| !name.is_empty()),
        }))
        .map_err(|error| CommandError::bad_request(error.to_string()))?;
        match at {
            Some(at) => setup.repositories[at] = entry.clone(),
            None if setup.repositories.len() >= MAX_REPOSITORIES => {
                return Err(CommandError::bad_request(format!(
                    "This person already has {MAX_REPOSITORIES} repositories. Remove one first."
                )));
            }
            None => setup.repositories.push(entry.clone()),
        }
        // Checks the name and the branch, and that both capabilities may be used here.
        crate::domains::capabilities::validation::validate_capability_refs(
            &self.ctx.db,
            self.ctx.org_id(),
            &personal::repository_refs(&setup.repositories),
        )
        .await?;
        self.save(person, &setup).await?;
        Ok(json!({
            "added": entry,
            "applies_from": "your next turn",
            "note": "You reach it with the person's own GitHub sign-in. It works only in a direct message with you or in their own chat in Everruns, never in a channel. If they have not connected GitHub yet, the first use asks them to.",
        }))
    }

    /// Whether the agent has the `tools scripts` command.
    async fn runs_scripts(&self) -> Result<bool, CommandError> {
        let resolved = crate::worker_link::platform_command_surface::session_capabilities(
            &self.ctx.db,
            self.ctx.capability_service.registry(),
            self.ctx.org_id(),
            &crate::domains::sessions::SessionService::new(self.ctx.db.clone())
                .get(&self.ctx.caller, self.session.id.uuid(), None)
                .await
                .map_err(CommandError::internal)?
                .ok_or_else(|| CommandError::not_found("Session"))?,
        )
        .await
        .map_err(CommandError::internal)?;
        Ok(resolved.iter().any(|capability| {
            everruns_integrations::bashkit::shell_code_mode::is_shell_code_mode_id(
                capability.capability_id(),
            )
        }))
    }

    fn plugins_allowed(&self) -> Result<(), CommandError> {
        match self.limits.plugins {
            true => Ok(()),
            false => Err(CommandError::forbidden(
                "People cannot add plugins to this agent",
            )),
        }
    }

    async fn plugin_names(&self, setup: &PersonalSetup) -> Result<Vec<String>, CommandError> {
        Ok(personal::plugins(&self.ctx.db, self.ctx.org_id(), setup)
            .await?
            .into_iter()
            .map(|plugin| plugin.name)
            .collect())
    }

    async fn find_plugins(
        &self,
        person: ActorId,
        arguments: &Value,
    ) -> Result<Value, CommandError> {
        self.plugins_allowed()?;
        let query = arguments["query"].as_str().unwrap_or_default();
        let mut found = session_load::find(self.ctx, self.session.id, query).await?;
        let theirs = self.plugin_names(&self.setup(person).await?).await?;
        found["this_person_has"] = json!(theirs);
        found["note"] = json!(
            "Add an approved one with set_my_plugin. For one that needs approval, tell the person which plugin to ask an organization admin to approve in Settings > Plugins."
        );
        Ok(found)
    }

    async fn set_plugin(&self, person: ActorId, arguments: &Value) -> Result<Value, CommandError> {
        let name = required(arguments, "plugin")?;
        let enabled = arguments["enabled"]
            .as_bool()
            .ok_or_else(|| CommandError::bad_request("`enabled` is required"))?;
        let (db, org) = (&self.ctx.db, self.ctx.org_id());
        let mut setup = self.setup(person).await?;
        if !enabled {
            let install = db.get_plugin_install_by_name(org, name).await?;
            let id = install.map(|i| everruns_contracts::plugin_capability_id(&i.public_id));
            let before = setup.capabilities.len();
            setup.capabilities.retain(|have| Some(have) != id.as_ref());
            if setup.capabilities.len() == before {
                return Err(CommandError::not_found_msg(format!(
                    "This person has no plugin named `{name}`"
                )));
            }
            self.save(person, &setup).await?;
            return Ok(json!({ "removed": name, "applies_from": "your next turn" }));
        }
        self.plugins_allowed()?;
        let install = session_load::ready(self.ctx, self.session.id, name).await?;
        let id = everruns_contracts::plugin_capability_id(&install.public_id);
        let base = self.base().await?;
        if base
            .iter()
            .any(|have| *have == id || have == everruns_contracts::ALL_APPROVED_PLUGINS_REF)
        {
            return Err(CommandError::conflict(format!(
                "`{name}` is part of the agent for everyone"
            )));
        }
        if setup.capabilities.contains(&id) {
            return Ok(json!({ "added": name, "changed": false }));
        }
        if self.plugin_names(&setup).await?.len() >= MAX_PLUGINS {
            return Err(CommandError::bad_request(format!(
                "This person already has {MAX_PLUGINS} plugins. Remove one first."
            )));
        }
        let definition: everruns_core::DeclarativeCapabilityDefinition =
            serde_json::from_value(install.definition.clone())
                .map_err(|error| CommandError::internal(error.into()))?;
        if let Some(part) = personal::protected_part(&definition) {
            return Err(CommandError::forbidden(format!(
                "`{name}` turns on `{part}`, which people cannot add for themselves"
            )));
        }
        let skills: Vec<String> = definition
            .skills
            .iter()
            .map(|skill| format!("{name}/{}", skill.name))
            .collect();
        let servers: Vec<&String> = definition
            .mcp_servers
            .iter()
            .flatten()
            .map(|s| s.0)
            .collect();
        setup.capabilities.push(id);
        self.save(person, &setup).await?;
        Ok(json!({
            "added": name,
            "version": install.version,
            "skills": skills,
            "mcp_servers": servers,
            "applies_from": "your next turn",
            "note": "If a server's only tool is sign_in_required, the person signs in first. Call that tool: it puts a Connect button under your reply, or they do it in Everruns (Settings, Connections). Do not add the server to their MCP servers as well.",
        }))
    }
}

fn no_script(name: &str) -> CommandError {
    CommandError::not_found_msg(format!(
        "This person saved no script named `{name}`. get_my_setup lists theirs."
    ))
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
