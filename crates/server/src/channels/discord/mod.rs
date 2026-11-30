//! Discord channel plumbing. The shared host owns orchestration; this module
//! owns Gateway lifecycle and current server-side credential resolution.
mod driver;
mod gateway;
pub(crate) use driver::DiscordHostDriver;
pub(crate) use gateway::spawn;
