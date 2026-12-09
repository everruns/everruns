//! A protocol5 execution profile cannot be downgraded by an old full writer.
//! Preflight occurs before clocks, credential revisions, feed or session mutation,
//! and tracks requirements across nested batches without cloning session images.
use super::*;
use crate::dp::ConfigChange;
use crate::runtime_services::{required, required_at_claim};
#[derive(Default)]
struct Requirements {
    sessions: HashMap<SessionId, bool>,
    policies: HashMap<String, bool>,
    agents: HashMap<(String, String), bool>,
}
impl ShardState {
    pub(super) fn guard_runtime(&self, command: &Command) -> Option<Response> {
        if self.active_protocol_version() < 5 {
            return None;
        }
        self.runtime_transition(command, &mut Requirements::default())
            .err()
            .map(|reason| Response::Rejected {
                reason: reason.into(),
            })
    }
    fn runtime_transition(
        &self,
        command: &Command,
        seen: &mut Requirements,
    ) -> std::result::Result<(), &'static str> {
        match command {
            Command::Batch { commands } | Command::Chain { commands } => {
                for command in commands {
                    self.runtime_transition(command, seen)?;
                }
            }
            Command::Redefine {
                session,
                definition,
            }
            | Command::Host {
                session,
                definition: Some(definition),
                ..
            } => {
                let held = *seen
                    .sessions
                    .entry(*session)
                    .or_insert_with(|| self.sessions.get(session).is_some_and(required_at_claim));
                let next = required(definition);
                if held && !next {
                    return Err("runtime5 definition cannot be replaced by a legacy declaration");
                }
                seen.sessions.insert(*session, held || next);
            }
            Command::Import { session, image }
            | Command::ImportFork { session, image }
            | Command::Revert { session, image, .. }
            | Command::ScheduleRestore { session, image, .. } => {
                if required(&image.definition)
                    && image
                        .next_definition
                        .as_ref()
                        .is_some_and(|next| !required(next))
                {
                    return Err("runtime5 image carries a legacy pending declaration");
                }
                let held = *seen
                    .sessions
                    .entry(*session)
                    .or_insert_with(|| self.sessions.get(session).is_some_and(required_at_claim));
                let next = required_at_claim(image);
                if held && !next {
                    return Err("runtime5 session image cannot be downgraded");
                }
                seen.sessions.insert(*session, held || next);
            }
            Command::Config { org, update, .. } => {
                let current = self.orgs.orgs.get(org);
                let held = *seen.policies.entry(org.clone()).or_insert_with(|| {
                    current.is_some_and(|config| config.runtime_policy.is_some())
                });
                let mut policy = false;
                for raw in &update.changes {
                    if raw.get("kind").and_then(serde_json::Value::as_str) == Some("RuntimePolicy")
                    {
                        if !matches!(
                            serde_json::from_value::<ConfigChange>(raw.clone()),
                            Ok(ConfigChange::RuntimePolicy(_))
                        ) {
                            return Err("malformed runtime5 policy");
                        }
                        policy = true;
                    }
                    match ConfigChange::parse(raw) {
                        Some(ConfigChange::Removal { of, id })
                            if (held || policy)
                                && ((of == "policy" && id == "runtime")
                                    || of == "runtime_policy") =>
                        {
                            return Err(
                                "committed runtime5 policy cannot be removed by a legacy update",
                            );
                        }
                        Some(ConfigChange::Agent(agent)) => {
                            let key = (org.clone(), agent.agent_id.clone());
                            let old = *seen.agents.entry(key.clone()).or_insert_with(|| {
                                current
                                    .and_then(|config| config.agents.get(&agent.agent_id))
                                    .is_some_and(|old| required(&old.package))
                            });
                            let next = required(&agent.package);
                            if old && !next {
                                return Err("runtime5 agent package cannot be downgraded");
                            }
                            seen.agents.insert(key, old || next);
                        }
                        _ => {}
                    }
                }
                if held && update.base_version == 0 && !policy {
                    return Err("full configuration omits the committed runtime5 policy");
                }
                seen.policies.insert(org.clone(), held || policy);
            }
            _ => {}
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "state_runtime_tests.rs"]
mod tests;
