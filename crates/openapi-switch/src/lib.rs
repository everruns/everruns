//! `utoipa` for everruns-server, switched by the `openapi` feature.
//!
//! The server names this crate `utoipa`. Schemas (`ToSchema`) are always real:
//! command parameter and output schemas are built from them at runtime. The
//! HTTP document's own macros (`#[utoipa::path]`, `IntoParams`, `OpenApi`)
//! are utoipa's with `openapi` on and no-ops with it off.

// Explicit items below shadow the glob's names of the same namespace.
pub use utoipa::*;

#[cfg(not(feature = "openapi"))]
pub use everruns_server_macros::{IntoParams, OpenApi, path};

/// Stand-in for `utoipa::IntoParams` when the `openapi` feature is off.
#[cfg(not(feature = "openapi"))]
pub trait IntoParams {}
#[cfg(not(feature = "openapi"))]
impl<T: ?Sized> IntoParams for T {}
