//! `utoipa` for everruns-server, switched by the `openapi` feature.
//!
//! The server names this crate `utoipa`. With `openapi` on it is utoipa
//! itself. With it off, every macro the server uses (`ToSchema`,
//! `IntoParams`, `OpenApi`, `#[utoipa::path]`) is a no-op and the traits are
//! blanket stand-ins, so neither utoipa nor its derive expansions are
//! compiled. Command parameter and output schemas, the only schemas the
//! running server needs, then come from the committed
//! `crates/server/command-schemas.json` (`domains::common::command_schemas`).

#[cfg(feature = "openapi")]
pub use utoipa::*;

#[cfg(not(feature = "openapi"))]
pub use everruns_server_macros::{IntoParams, OpenApi, ToSchema, path};

/// Stand-in for `utoipa::IntoParams` when the `openapi` feature is off.
#[cfg(not(feature = "openapi"))]
pub trait IntoParams {}
#[cfg(not(feature = "openapi"))]
impl<T: ?Sized> IntoParams for T {}

/// Stand-in for `utoipa::ToSchema` when the `openapi` feature is off: a
/// marker the no-op derive implements, with no schema behind it. Not a
/// blanket impl, so the server's `CommandSchema` blanket impl over
/// `ToSchema` types still leaves room for its hand-written impls.
#[cfg(not(feature = "openapi"))]
pub trait ToSchema {}
