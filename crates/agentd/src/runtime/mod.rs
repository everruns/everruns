//! Everruns hosting interfaces and runtime composition.

pub(crate) mod authority;
#[cfg(test)]
pub(crate) mod claim_tests;
pub(crate) mod conversation;
pub mod dp;
pub mod host;
pub mod hosting;
pub mod platform;
pub mod platform_store;
pub(crate) mod queries;
pub(crate) mod services;
