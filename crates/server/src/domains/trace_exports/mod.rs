//! Customer-owned export configuration. Platform observability stays independent.
mod model;
pub mod router;
pub mod transport;
pub use model::*;

pub mod commands;

pub mod destination_history;

pub mod health;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod native_tests;
