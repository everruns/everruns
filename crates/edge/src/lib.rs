//! Everruns platform edge. Credential exchange, platform command translation
//! and record-vs-runtime routing belong here, outside generic agentd.
//!
//! The crate depends on generic gateway/token/file-service APIs only. It
//! does not depend on the platform server or introduce a reverse dependency.
pub mod cli;
mod commands;
mod router;
pub use router::Edge;
