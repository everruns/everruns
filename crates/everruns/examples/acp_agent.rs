//! An agent for editors, served over the Agent Client Protocol.
//!
//! It works in the folder the client opened, asks before it runs a command,
//! and can ask questions through a form.
//!
//! ```bash
//! cargo install --path crates/everruns --example acp_agent \
//!     --features acp,bashkit,openai
//! ```
//!
//! Then add it to a client. In Zed's `settings.json`:
//!
//! ```json
//! {
//!   "agent_servers": {
//!     "Release notes": {
//!       "type": "custom",
//!       "command": "acp_agent",
//!       "env": { "OPENAI_API_KEY": "sk-..." }
//!     }
//!   }
//! }
//! ```

use everruns::acp::{AcpServer, OpenSession};
use everruns::permissions::{PermissionScope, Permissions};
use everruns::{Agent, BashkitShell, OpenAI, WorkspacePolicy};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = OpenAI::from_env()?;
    AcpServer::new("release-notes", move |open: &OpenSession| {
        Agent::builder()
            .instructions(
                "You write release notes for the project in your workspace. Read \
                 its changelog and recent changes, ask who the notes are for \
                 when it is unclear, and write them to RELEASE_NOTES.md.",
            )
            .provider(provider.clone())
            .model("gpt-6.2-sol")
            .workspace(open.cwd())
            .workspace_policy(WorkspacePolicy::read_write())
            .capability(BashkitShell::new())
            .permissions(Permissions::new().ask_up_to("tool.bash", PermissionScope::Chat))
            .permission_approver(open.approver())
            .ask_user(open.questions())
            .build()
    })
    .title("Release notes")
    .version(env!("CARGO_PKG_VERSION"))
    .serve_stdio()
    .await?;
    Ok(())
}
