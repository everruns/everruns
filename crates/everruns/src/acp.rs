//! Serve an agent to editors and other clients over the
//! [Agent Client Protocol](https://agentclientprotocol.com) (ACP).
//!
//! A client such as Zed starts the program, sends it prompts on stdin and
//! reads the answers, tool calls, plans and questions from stdout.
//! [`AcpServer`] gives every session the client opens an [`Agent`] of its own:
//!
//! ```no_run
//! # #[cfg(all(feature = "bashkit", feature = "openai"))]
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use everruns::acp::{AcpServer, OpenSession};
//! use everruns::permissions::{PermissionScope, Permissions};
//! use everruns::{Agent, BashkitShell, OpenAI, WorkspacePolicy};
//!
//! let provider = OpenAI::from_env()?;
//! AcpServer::new("release-notes", move |open: &OpenSession| {
//!     Agent::builder()
//!         .instructions("Write release notes from the folder you work in.")
//!         .provider(provider.clone())
//!         .model("gpt-6.2-sol")
//!         .workspace(open.cwd())
//!         .workspace_policy(WorkspacePolicy::read_write())
//!         .capability(BashkitShell::new())
//!         .permissions(Permissions::new().ask_up_to("tool.bash", PermissionScope::Chat))
//!         .permission_approver(open.approver())
//!         .ask_user(open.questions())
//!         .build()
//! })
//! .serve_stdio()
//! .await?;
//! # Ok(())
//! # }
//! # #[cfg(not(all(feature = "bashkit", feature = "openai")))]
//! # fn main() {}
//! ```
//!
//! Stdout belongs to the protocol: print logs to stderr.
//!
//! - [`OpenSession::approver`] asks the person in the client before a tool
//!   runs. No answer refuses the call.
//! - [`OpenSession::questions`] shows the agent's questions as a form.
//! - MCP servers configured in the client are added to the session, unless
//!   [`AcpServer::client_mcp_servers`] turns that off.
//!
//! Protocol version 1 is always served. The draft version 2 needs the
//! `acp-v2` feature; its wire format still changes.
//!
//! An application that owns its sessions implements the traits in [`host`]
//! instead of using [`AcpServer`]. Yolop does. Asking before a tool runs needs
//! the `builtins` feature, which is on by default.
//!
//! [`Agent`]: crate::Agent

mod agent_host;
#[cfg(feature = "builtins")]
mod approvals;
mod bridge;
mod client;
mod commands;
mod feed;
pub mod host;
mod paths;
mod protocol;
mod questions;
mod server;
mod text;
mod turn;
#[cfg(feature = "acp-v2")]
mod v2;

#[cfg(test)]
mod tests;

/// The protocol crate. Its types appear in [`host`].
pub use agent_client_protocol;

pub use agent_host::AcpServer;
#[cfg(feature = "builtins")]
pub use approvals::AcpApprover;
pub use host::OpenSession;
pub use questions::AcpQuestions;

fn invalid_params(message: impl Into<String>) -> agent_client_protocol::Error {
    agent_client_protocol::Error::invalid_params().data(message.into())
}

fn internal_error(message: impl Into<String>) -> agent_client_protocol::Error {
    agent_client_protocol::Error::internal_error().data(message.into())
}
