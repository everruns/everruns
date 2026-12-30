#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! One shared agent that each person extends for themselves.

use std::sync::Arc;

use everruns::permissions::Approver;
use everruns::{
    Agent, BashkitShell, BuildError, Engine, McpServer, MemoryDirectory, Model, Session,
    SessionControlError, WorkspacePolicy,
};

mod setup;
mod tools;

pub use setup::{Days, Person, Schedule, Server, Setup};
pub use tools::setup_tools;

pub const MODEL: &str = "gpt-6.2-sol";

/// The shared agent plus everything `person` added to it.
pub fn agent_for(
    person: &Arc<Person>,
    model: Model,
    approver: impl Approver + 'static,
) -> Result<Agent, BuildError> {
    let setup = person.setup();
    let mut instructions = include_str!("resources/instructions.md").to_owned();
    if !setup.instructions.is_empty() {
        instructions.push_str("\nThis person asked you to work like this:\n");
        for instruction in &setup.instructions {
            instructions.push_str(&format!("- {instruction}\n"));
        }
    }
    let mut agent = Agent::builder()
        .name("personal-agent")
        .instructions(instructions)
        .model(model)
        .workspace(person.files())
        .workspace_policy(WorkspacePolicy::read_write())
        .memory(MemoryDirectory::directory("notes", person.notes()))
        .capability(BashkitShell::new())
        .capability("web_fetch")
        .permission_approver(approver);
    for tool in setup_tools(person) {
        agent = agent.tool(tool);
    }
    agent.build()
}

/// A person's running chat.
pub struct Chat {
    pub person: Arc<Person>,
    pub session: Session,
    connected: Vec<Server>,
}

impl Chat {
    pub fn start(engine: &Engine, person: Arc<Person>, agent: Agent) -> Self {
        Self {
            session: engine.create(agent),
            person,
            connected: Vec::new(),
        }
    }

    /// Bring the chat up to date with the person's MCP servers. Called before
    /// each message, so what they add in one is there for the next.
    pub async fn connect(&mut self) -> Result<(), SessionControlError> {
        let wanted = self.person.setup().mcp_servers;
        for server in &self.connected {
            if !wanted.iter().any(|kept| kept.name == server.name) {
                self.session.remove_mcp_server(&server.name).await?;
            }
        }
        for server in &wanted {
            if !self.connected.contains(server) {
                self.session
                    .add_mcp_server(McpServer::http(&server.name, &server.url))
                    .await?;
            }
        }
        self.connected = wanted;
        Ok(())
    }
}
