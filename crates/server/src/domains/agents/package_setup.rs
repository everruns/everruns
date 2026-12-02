//! A template imports as a paused, harmless shell. Its original package and answers
//! survive browser restarts. Completing setup atomically installs normal configuration;
//! publication and starting schedules remain explicit existing operations.
//! The import dispatcher boxes staging so its state machine does not inflate
//! ordinary import/sync futures on the default task stack.
use super::{AGENT_MANAGE, AGENT_VIEW, GetAgent, PauseAgent, packages};
use crate::domains::common::*;
use everruns_core::agent_package::{AgentPackage, Format};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

pub(crate) async fn stage(
    ctx: &Ctx,
    package: &AgentPackage,
    target: Option<&str>,
) -> Result<(super::record::Agent, bool), CommandError> {
    crate::storage::transaction::scope(
        &ctx.db,
        stage_inner(ctx, package, target),
        CommandError::internal,
    )
    .await
}

pub(crate) async fn original_template(
    ctx: &Ctx,
    agent: &super::record::Agent,
) -> Result<Option<AgentPackage>, CommandError> {
    let state = ctx
        .db
        .get_agent_package_setup(ctx.org_id(), agent.internal_id)
        .await?;
    match state {
        Some(state) if state["completed"] == false => Ok(Some(
            AgentPackage::parse(&state["template"].to_string(), Format::Json)
                .map_err(packages::package_error)?,
        )),
        _ => Ok(None),
    }
}

pub(crate) async fn preview(
    ctx: &Ctx,
    package: &AgentPackage,
    value: Value,
) -> Result<Value, CommandError> {
    Ok(
        json!({"valid":true,"diagnostics":[],"name":package.manifest.name,"preview":value,"setup_required":true,"requirements":super::package_requirements::check(ctx, package, None).await?}),
    )
}

async fn stage_inner(
    ctx: &Ctx,
    package: &AgentPackage,
    target: Option<&str>,
) -> Result<(super::record::Agent, bool), CommandError> {
    // THREAT[TM-ADOPTION-001]: imports install only a suspended, non-executable shell.
    if target.is_some() {
        return Err(CommandError::bad_request(
            "Adopt templates as new agents; configure an installation through its setup page",
        ));
    }
    super::managed::check_high_risk_caps(ctx, &package.manifest.capabilities).await?;
    for worker in &package.manifest.agents {
        super::managed::check_high_risk_caps(ctx, &worker.capabilities).await?;
    }
    let snapshot: Value = serde_json::from_str(
        &package
            .to_string(Format::Json)
            .map_err(packages::package_error)?,
    )
    .map_err(|e| CommandError::internal(e.into()))?;
    let digest: String = Sha256::digest(snapshot.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if let Some(id) = ctx
        .db
        .pending_agent_package_setup(ctx.org_id(), &digest)
        .await?
    {
        return Ok((
            GetAgent {
                id: everruns_contracts::typed_id::AgentId::from_uuid(id).to_string(),
            }
            .run(ctx)
            .await?,
            false,
        ));
    }
    let mut shell = package.clone();
    shell.manifest = serde_json::from_value(json!({
        "name": super::examples::unique_name(ctx, &package.manifest.name).await?,
        "display_name": package.manifest.display_name,
        "description": package.manifest.description,
        "localizations": package.manifest.localizations,
        "instructions": "Setup is incomplete. Finish adoption before using this agent.",
        "tags": package.manifest.tags.iter().cloned().chain(std::iter::once("setup:pending".to_string())).collect::<Vec<_>>()
    }))
    .map_err(|e| CommandError::internal(e.into()))?;
    shell.manifest.channels = package.manifest.channels.clone();
    for channel in shell.manifest.channels.values_mut() {
        channel.enabled = false;
    }
    let (agent, created) = Box::pin(packages::apply(ctx, &shell, None)).await?;
    PauseAgent {
        agent_id: agent.name.clone(),
    }
    .run(ctx)
    .await?;
    ensure_identity(ctx, &agent).await?;
    ctx.db
        .create_agent_package_setup(
            ctx.org_id(),
            agent.internal_id,
            &snapshot,
            &json!({}),
            &digest,
        )
        .await?;
    Ok((GetAgent { id: agent.name }.run(ctx).await?, created))
}

async fn ensure_identity(
    ctx: &Ctx,
    agent: &super::record::Agent,
) -> Result<everruns_contracts::typed_id::VirtualUserId, CommandError> {
    let row = ctx
        .db
        .get_agent_by_public_id(ctx.org_id(), &agent.public_id.to_string())
        .await?
        .ok_or_else(|| CommandError::not_found("Agent"))?;
    let (identity, _) = crate::domains::virtual_users::lifecycle::ensure_identity_for_agent(
        &ctx.db,
        ctx.org_id(),
        &row,
    )
    .await?;
    Ok(identity)
}

async fn stored(
    ctx: &Ctx,
    id: &str,
) -> Result<(super::record::Agent, Value, AgentPackage), CommandError> {
    let agent = GetAgent { id: id.into() }.run(ctx).await?;
    let state = ctx
        .db
        .get_agent_package_setup(ctx.org_id(), agent.internal_id)
        .await?
        .ok_or_else(|| CommandError::not_found("Agent setup"))?;
    let package = AgentPackage::parse(&state["template"].to_string(), Format::Json)
        .map_err(packages::package_error)?;
    Ok((agent, state, package))
}

async fn requirements(
    ctx: &Ctx,
    agent: &super::record::Agent,
    state: &Value,
    package: &AgentPackage,
    preflight: bool,
) -> Result<Vec<Value>, CommandError> {
    let mut checks = super::package_requirements::check(ctx, package, Some(agent)).await?;
    if state["completed"] == true {
        let mut actual = packages::export(ctx, &agent.public_id.to_string()).await?;
        if preflight {
            Box::pin(packages::request(ctx, &actual)).await?;
        }
        // Draft/optional channels do not hold up activation. Explicit authored
        // requirements above still apply, even when a channel is disabled.
        actual.manifest.requires.channels.retain(|name| {
            package
                .manifest
                .channels
                .get(name)
                .is_some_and(|channel| channel.enabled)
        });
        for check in super::package_requirements::check(ctx, &actual, Some(agent)).await? {
            merge_check(&mut checks, check);
        }
        // Shared workers retain their configuration and identity, but must also be ready.
        for member in actual.manifest.members.iter().flatten() {
            let worker = GetAgent { id: member.clone() }.run(ctx).await?;
            let mut worker_package = packages::export(ctx, &worker.public_id.to_string()).await?;
            if worker_package.manifest.setup.is_some() {
                checks.push(json!({"kind":"agent_setup","name":worker.name,"status":"missing"}));
                continue;
            }
            if preflight {
                Box::pin(packages::request(ctx, &worker_package)).await?;
            }
            worker_package.manifest.requires.channels.clear();
            for mut check in
                super::package_requirements::check(ctx, &worker_package, Some(&worker)).await?
            {
                check["name"] = json!(format!(
                    "{}: {}",
                    worker.name,
                    check["name"].as_str().unwrap_or_default()
                ));
                merge_check(&mut checks, check);
            }
        }
    }
    if let Some(workers) = state
        .pointer("/provenance/workers")
        .and_then(Value::as_array)
    {
        for (manifest, installed) in package.manifest.agents.iter().zip(workers) {
            let worker = GetAgent {
                id: installed["id"].as_str().unwrap_or_default().into(),
            }
            .run(ctx)
            .await?;
            let worker_package =
                AgentPackage::new(manifest.clone()).map_err(packages::package_error)?;
            for mut check in
                super::package_requirements::check(ctx, &worker_package, Some(&worker)).await?
            {
                check["name"] = json!(format!(
                    "{}: {}",
                    worker.name,
                    check["name"].as_str().unwrap_or_default()
                ));
                merge_check(&mut checks, check);
            }
            let mut actual = packages::export(ctx, &worker.public_id.to_string()).await?;
            if preflight {
                Box::pin(packages::request(ctx, &actual)).await?;
            }
            actual.manifest.requires.channels.clear();
            for mut check in super::package_requirements::check(ctx, &actual, Some(&worker)).await?
            {
                check["name"] = json!(format!(
                    "{}: {}",
                    worker.name,
                    check["name"].as_str().unwrap_or_default()
                ));
                merge_check(&mut checks, check);
            }
        }
    }
    Ok(checks)
}

fn merge_check(checks: &mut Vec<Value>, check: Value) {
    if let Some(existing) = checks
        .iter_mut()
        .find(|item| item["kind"] == check["kind"] && item["name"] == check["name"])
    {
        if check["status"] != "met" {
            *existing = check;
        }
    } else {
        checks.push(check);
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct GetAgentSetup {
    pub agent_id: String,
}

#[command(name="get_agent_setup",category="agents",description="Inspect an agent adoption. Returns setup inputs, saved answers, dependency checks and revision. No credentials are returned.",method="GET",path="/v1/platform/agents/{agent_id}/setup",policy=AGENT_VIEW,http=plain,read_only=true,cli=CliRoute::new(&["agents", "setup"], "get").with_examples(&[CliExample::new("Review the answers and missing dependencies before starting a template", "everruns agents setup get --agent-id agent_01h9")]))]
impl Command for GetAgentSetup {
    type Output = Value;
    async fn execute(self, ctx: &Ctx) -> Result<Value, CommandError> {
        let (agent, state, package) = stored(ctx, &self.agent_id).await?;
        let requirements = requirements(ctx, &agent, &state, &package, false).await?;
        Ok(
            json!({"setup":package.manifest.setup,"answers":state["answers"],"revision":state["revision"],"completed":state["completed"],"started":state["started"],"provenance":state["provenance"],"requirements":requirements,"service_identity_id":agent.service_virtual_user_id}),
        )
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
/// Current revision and acknowledgement required to start a configured installation.
pub struct StartSetupRequest {
    #[schema(example = 2)]
    pub revision: i64,
    /// Acknowledge secure secret setup without ever reading or submitting a secret value.
    #[serde(default)]
    #[schema(example = false)]
    pub confirm_unchecked: bool,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct StartAgentSetup {
    pub agent_id: String,
    #[serde(flatten)]
    pub req: StartSetupRequest,
}

#[command(name="start_agent_setup",category="agents",description="Start a configured agent adoption. Checks dependencies, publishes declared channels, binds Slack conversations and enables declared schedules. Requires channel-publication permission and the current setup revision.",method="POST",path="/v1/platform/agents/{agent_id}/setup/start",policy=AGENT_MANAGE,http=plain,request_body(StartSetupRequest),cli=CliRoute::new(&["agents", "setup"], "start").with_examples(&[CliExample::new("Activate a finished installation at the revision shown by setup get", "everruns agents setup start --agent-id agent_01h9 --revision 2 --reason 'Activate the reviewed installation'")]))]
impl Command for StartAgentSetup {
    type Output = Value;
    async fn execute(self, ctx: &Ctx) -> Result<Value, CommandError> {
        super::queries::ensure_not_built_in(&ctx.db, ctx.org_id(), &self.agent_id, "modify")
            .await?;
        let (agent, state, package) = stored(ctx, &self.agent_id).await?;
        ctx.db
            .lock_agent_definition(ctx.org_id(), agent.internal_id)
            .await?;
        super::source::ensure_writable(ctx, agent.public_id).await?;
        if state["completed"] != true
            || state["started"] == true
            || state["revision"].as_i64() != Some(self.req.revision)
        {
            return Err(CommandError::conflict(
                "Setup is incomplete, changed or already started",
            ));
        }
        let requirements = requirements(ctx, &agent, &state, &package, true).await?;
        if requirements.iter().any(|r| {
            r["status"] == "missing" || (r["status"] == "unchecked" && !self.req.confirm_unchecked)
        }) {
            return Err(CommandError::bad_request(
                "Resolve all setup requirements before starting",
            ));
        }
        super::ResumeAgent {
            agent_id: agent.public_id.to_string(),
        }
        .run(ctx)
        .await?;
        let channels = super::package_triggers::channels(ctx, &agent.name).await?;
        for (name, intent) in &package.manifest.channels {
            if !intent.enabled {
                continue;
            }
            let channel = channels
                .iter()
                .find(|c| c.name.as_ref() == Some(name))
                .ok_or_else(|| CommandError::bad_request("Setup channel was removed"))?;
            crate::domains::agent_channels::PublishAgentChannel {
                agent_id: agent.name.clone(),
                channel_id: channel.channel.public_id.to_string(),
            }
            .run(ctx)
            .await?;
        }
        let triggers = crate::domains::agent_triggers::ListAgentTriggers {
            agent_id: agent.public_id.to_string(),
            include_archived: false,
        }
        .run(ctx)
        .await?;
        let setup = package.manifest.setup.as_ref().expect("stored template");
        for (name, intent) in &package.manifest.triggers {
            let trigger = triggers
                .iter()
                .find(|t| t.name.as_ref() == Some(name))
                .ok_or_else(|| CommandError::bad_request("Setup trigger was removed"))?;
            let mut req = json!({"enabled":intent.enabled});
            if let Some(binding) = setup
                .conversations
                .iter()
                .find(|b| b.triggers.contains(name))
            {
                let channel = channels
                    .iter()
                    .find(|c| c.name.as_ref() == Some(&binding.channel))
                    .ok_or_else(|| CommandError::bad_request("Setup channel was removed"))?;
                req["target_channel_id"] = json!(channel.channel.public_id.to_string());
                req["target_binding_key"] = json!(format!(
                    "slack:channel:{}",
                    state["answers"][&binding.input]
                        .as_str()
                        .unwrap_or_default()
                ));
            }
            crate::domains::agent_triggers::UpdateAgentTriggerCmd {
                agent_id: agent.public_id.to_string(),
                trigger_id: trigger.id.to_string(),
                req: serde_json::from_value(req).map_err(|e| CommandError::internal(e.into()))?,
            }
            .run(ctx)
            .await?;
        }
        // THREAT[TM-ADOPTION-003]: revision CAS and command transactions prevent replay/partial activation.
        if !ctx
            .db
            .start_agent_package_setup(ctx.org_id(), agent.internal_id, self.req.revision)
            .await?
        {
            return Err(CommandError::conflict(
                "Setup changed; reload before starting",
            ));
        }
        super::UpdateAgentCmd {
            id: agent.public_id.to_string(),
            req: super::types::UpdateAgentRequest {
                tags: Some(
                    agent
                        .tags
                        .iter()
                        .filter(|tag| tag.as_str() != "setup:pending")
                        .cloned()
                        .collect(),
                ),
                ..Default::default()
            },
        }
        .run(ctx)
        .await?;
        GetAgentSetup {
            agent_id: agent.public_id.to_string(),
        }
        .run(ctx)
        .await
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
/// Revisioned setup answers that may be saved as a draft or finished.
pub struct SetupAnswers {
    #[schema(example = 1)]
    pub revision: i64,
    #[schema(example = json!({"owner":"release-team"}))]
    pub answers: Value,
    /// Validate and install configured behavior. The agent stays paused for explicit activation.
    #[serde(default)]
    #[schema(example = false)]
    pub finish: bool,
}
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct SaveAgentSetup {
    pub agent_id: String,
    #[serde(flatten)]
    pub req: SetupAnswers,
}

#[command(name="save_agent_setup",category="agents",description="Save or finish an agent adoption with an expected revision. Finish validates the concrete package and keeps the agent paused; Start later to publish channels and enable schedules.",method="PUT",path="/v1/platform/agents/{agent_id}/setup",policy=AGENT_MANAGE,http=plain,request_body(SetupAnswers),cli=CliRoute::new(&["agents", "setup"], "save").with_examples(&[CliExample::new("Save a draft answer before finishing an adopted template", "everruns agents setup save --agent-id agent_01h9 --revision 1 --answers '{\"name\":\"housekeeping\"}' --reason 'Configure housekeeping'")]))]
impl Command for SaveAgentSetup {
    type Output = Value;
    async fn execute(self, ctx: &Ctx) -> Result<Value, CommandError> {
        super::queries::ensure_not_built_in(&ctx.db, ctx.org_id(), &self.agent_id, "modify")
            .await?;
        let (agent, state, package) = stored(ctx, &self.agent_id).await?;
        ctx.db
            .lock_agent_definition(ctx.org_id(), agent.internal_id)
            .await?;
        if state["revision"].as_i64() != Some(self.req.revision) || state["completed"] == true {
            return Err(CommandError::conflict(
                "Setup changed; reload before saving",
            ));
        }
        super::source::ensure_writable(ctx, agent.public_id).await?;
        let setup = package
            .manifest
            .setup
            .as_ref()
            .ok_or_else(|| CommandError::bad_request("Missing setup contract"))?;
        // Partial drafts may omit required values, but never accept unknown fields or oversized data.
        let mut partial = setup.clone();
        relax_draft(&mut partial.inputs);
        let answers = if self.req.finish {
            setup.answers(&self.req.answers)
        } else {
            partial.answers(&self.req.answers)
        }
        .map_err(packages::package_error)?;
        if self.req.finish {
            let mut configured = package
                .configure(&answers)
                .map_err(packages::package_error)?;
            if !setup.bindings.iter().any(|binding| binding.path == "/name") {
                configured.manifest.name = agent.name.clone();
            }
            // Imported schedules must never run before the operator activates this installation.
            for trigger in configured.manifest.triggers.values_mut() {
                trigger.enabled = false;
            }
            for channel in configured.manifest.channels.values_mut() {
                channel.enabled = false;
            }
            for worker in &mut configured.manifest.agents {
                worker.name =
                    super::examples::unique_name(ctx, &format!("{}-{}", agent.name, worker.name))
                        .await?;
                for trigger in worker.triggers.values_mut() {
                    trigger.enabled = false;
                }
                for channel in worker.channels.values_mut() {
                    channel.enabled = false;
                }
            }
            if !configured
                .manifest
                .tags
                .iter()
                .any(|tag| tag == "setup:pending")
            {
                configured.manifest.tags.push("setup:pending".into());
            }
            if !configured
                .manifest
                .tags
                .iter()
                .any(|tag| tag == "setup:adopted")
            {
                configured.manifest.tags.push("setup:adopted".into());
            }
            let (configured_agent, _) =
                Box::pin(packages::apply(ctx, &configured, Some(&agent.name))).await?;
            let mut workers = Vec::new();
            for worker in &configured.manifest.agents {
                let worker = GetAgent {
                    id: worker.name.clone(),
                }
                .run(ctx)
                .await?;
                PauseAgent {
                    agent_id: worker.public_id.to_string(),
                }
                .run(ctx)
                .await?;
                let identity = ensure_identity(ctx, &worker).await?;
                workers.push(json!({"id":worker.public_id.to_string(),"name":worker.name,"service_identity_id":identity}));
            }
            let mut provenance = state["provenance"].clone();
            provenance["workers"] = json!(workers);
            let mut linked_workers = Vec::new();
            for name in configured.manifest.members.iter().flatten() {
                let worker = GetAgent { id: name.clone() }.run(ctx).await?;
                linked_workers.push(json!({"id":worker.public_id.to_string(),"name":worker.name}));
            }
            provenance["linked_workers"] = json!(linked_workers);
            ctx.db
                .agent_package_setup_provenance(ctx.org_id(), agent.internal_id, &provenance)
                .await?;
            let channels = super::package_triggers::channels(ctx, &configured_agent.name).await?;
            for binding in &setup.conversations {
                let channel = channels
                    .iter()
                    .find(|c| c.name.as_deref() == Some(binding.channel.as_str()))
                    .ok_or_else(|| CommandError::bad_request("Setup channel is missing"))?;
                let mut config = channel.channel.channel_config.clone();
                config["channel_id"] = answers[&binding.input].clone();
                crate::domains::agent_channels::UpdateAgentChannelCmd {
                    agent_id: configured_agent.name.clone(),
                    channel_id: channel.channel.public_id.to_string(),
                    req: crate::domains::agent_channels::types::UpdateAgentChannelRequest {
                        channel_config: Some(config),
                        enabled: None,
                    },
                }
                .run(ctx)
                .await?;
            }
        }
        if !ctx
            .db
            .save_agent_package_setup(
                ctx.org_id(),
                agent.internal_id,
                self.req.revision,
                &answers,
                self.req.finish,
            )
            .await?
        {
            return Err(CommandError::conflict(
                "Setup changed; reload before saving",
            ));
        }
        GetAgentSetup {
            agent_id: agent.public_id.to_string(),
        }
        .run(ctx)
        .await
    }
}

/// Drafts may contain an unfinished nested object; defaults and property definitions stay intact.
fn relax_draft(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    for key in [
        "required",
        "dependentRequired",
        "minLength",
        "minItems",
        "minProperties",
        "minimum",
        "exclusiveMinimum",
        "const",
        "enum",
        "format",
        "contains",
        "minContains",
    ] {
        object.remove(key);
    }
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        for property in properties.values_mut() {
            relax_draft(property);
        }
    }
    for key in ["items", "additionalProperties", "contains"] {
        if let Some(child) = object.get_mut(key) {
            relax_draft(child);
        }
    }
    if let Some(items) = object.get_mut("prefixItems").and_then(Value::as_array_mut) {
        for item in items {
            relax_draft(item);
        }
    }
}
