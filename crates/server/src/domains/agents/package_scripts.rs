//! Saved scripts in agent packages: export, import and source ownership.
//!
//! Decisions:
//! - Scripts match by name, which is already unique per agent.
//! - A script a package declared is `package_owned`. A pull-only GitHub
//!   source exports and owns only those: it refuses local edits to them and
//!   archives one the repository removed, while scripts the agent saved for
//!   itself stay local. A two-way source owns every script (adoption), so a
//!   script the agent saves is written back to the repository.
//! - Imports go through the script commands, so the same limits and
//!   validation apply as to the API. Like the API, an update cannot clear a
//!   stored input schema; remove and re-add the script to drop one.

use super::record::Agent;
use crate::domains::agent_scripts::{
    CreateAgentScript, DeleteAgentScript, UpdateAgentScriptCmd,
    types::{CreateAgentScriptRequest, UpdateAgentScriptRequest},
};
use crate::domains::common::*;
use crate::storage::AgentScriptRow;
use everruns_contracts::typed_id::AgentId;
use everruns_core::agent_package::{AgentPackage, Script};
use std::collections::BTreeMap;

async fn rows(ctx: &Ctx, agent: &Agent) -> Result<Vec<AgentScriptRow>, CommandError> {
    Ok(ctx
        .db
        .list_agent_scripts(ctx.org_id(), AgentId::from_uuid(agent.internal_id), false)
        .await?)
}

/// The agent's scripts as package declarations. `owned_only` keeps the ones
/// a package declared (pull-only sources).
pub(crate) async fn export(
    ctx: &Ctx,
    agent: &Agent,
    owned_only: bool,
) -> Result<BTreeMap<String, Script>, CommandError> {
    Ok(rows(ctx, agent)
        .await?
        .into_iter()
        .filter(|row| row.package_owned || !owned_only)
        .map(|row| {
            (
                row.name,
                Script {
                    description: row.description,
                    input_schema: row.input_schema,
                    body: row.body,
                },
            )
        })
        .collect())
}

/// Create or update the package's scripts on `agent`, before its triggers
/// (a trigger may only name an existing script).
pub(crate) async fn apply(
    ctx: &Ctx,
    agent: &Agent,
    package: &AgentPackage,
) -> Result<(), CommandError> {
    let declared = &package.manifest.scripts;
    if declared.is_empty() {
        return Ok(());
    }
    let existing = rows(ctx, agent).await?;
    for (name, script) in declared {
        let id = match existing.iter().find(|row| &row.name == name) {
            Some(row) => {
                if row.description != script.description
                    || row.input_schema != script.input_schema
                    || row.body != script.body
                {
                    UpdateAgentScriptCmd {
                        agent_id: agent.public_id.to_string(),
                        script_id: row.id.to_string(),
                        req: UpdateAgentScriptRequest {
                            description: Some(script.description.clone()),
                            input_schema: script.input_schema.clone(),
                            body: Some(script.body.clone()),
                        },
                    }
                    .run(ctx)
                    .await
                    .map_err(|e| prefixed(name, e))?;
                }
                row.id
            }
            None => {
                CreateAgentScript {
                    agent_id: agent.public_id.to_string(),
                    req: CreateAgentScriptRequest {
                        name: name.clone(),
                        description: script.description.clone(),
                        input_schema: script.input_schema.clone(),
                        body: script.body.clone(),
                    },
                }
                .run(ctx)
                .await
                .map_err(|e| prefixed(name, e))?
                .id
            }
        };
        ctx.db
            .set_agent_script_package_owned(ctx.org_id(), id, true)
            .await?;
    }
    Ok(())
}

fn prefixed(name: &str, error: CommandError) -> CommandError {
    CommandError::bad_request(format!("scripts.{name}: {error}"))
}

/// A two-way source owns every script, so the next package from GitHub
/// finds the ones it wrote.
pub(crate) async fn adopt(ctx: &Ctx, agent: &Agent) -> Result<(), CommandError> {
    for row in rows(ctx, agent).await? {
        if !row.package_owned {
            ctx.db
                .set_agent_script_package_owned(ctx.org_id(), row.id, true)
                .await?;
        }
    }
    Ok(())
}

/// After a source applied `package`: archive owned scripts it no longer names.
pub(crate) async fn release_removed(
    ctx: &Ctx,
    agent: &Agent,
    package: &AgentPackage,
) -> Result<(), CommandError> {
    for row in rows(ctx, agent).await? {
        if row.package_owned && !package.manifest.scripts.contains_key(&row.name) {
            DeleteAgentScript {
                agent_id: agent.public_id.to_string(),
                script_id: row.id.to_string(),
            }
            .run(ctx)
            .await?;
        }
    }
    Ok(())
}
