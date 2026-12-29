// Permissions domain: what people allowed an agent to do from a chat.
//
// Spec: knowledge/execution/permissions.md. The runtime decides whether a
// call needs a person; this side knows who the person is, who else may
// answer, and keeps what they allowed.

pub mod commands;
pub mod rules;
pub mod store;
pub mod worker;

pub use commands::*;

#[cfg(test)]
mod tests;
