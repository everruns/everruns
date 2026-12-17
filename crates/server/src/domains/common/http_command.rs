//! The HTTP binding a command declares with `#[command(http = <mode>)]`.
//!
//! Decision (2026-12-17): the binding lives with the commands, the generic
//! axum handler that serves it in `api::command_http`. The command macro
//! names only what is here (the response shape and the OpenAPI operation), so
//! domain code does not depend on the HTTP layer and the two build as
//! separate crates.

use super::Command;

/// A command served over REST by the generic handler. Implemented by
/// `#[command(http = <mode>)]`; `Respond` is the response shape (one of
/// [`respond`]).
pub trait HttpCommand: Command {
    type Respond;
}

/// Response shapes, named as in `#[command(http = <mode>)]`.
pub mod respond {
    pub struct Plain;
    pub struct WithUrls;
    pub struct Created;
    pub struct CreatedWithUrls;
    pub struct NoContent;
    pub struct List;
    pub struct ListWithUrls;
    /// A bare JSON array of URL-decorated items, for routes that predate
    /// `ListResponse` and must keep their shape.
    pub struct VecWithUrls;
    pub struct PaginatedWithUrls;
}

/// OpenAPI operation of one `#[command(http = ..)]` command.
pub struct CommandOpenApi {
    /// The command's name, so the set of command-backed routes is known
    /// (personal access token scopes classify them from the command).
    name: &'static str,
    #[cfg(feature = "openapi")]
    add: fn(&mut utoipa::openapi::OpenApi),
}

inventory::collect!(CommandOpenApi);

impl CommandOpenApi {
    /// A command-backed route in a build without the OpenAPI document.
    #[cfg(not(feature = "openapi"))]
    pub const fn named(name: &'static str) -> Self {
        Self { name }
    }

    #[cfg(feature = "openapi")]
    pub const fn of<P>(name: &'static str) -> Self
    where
        P: utoipa::Path + utoipa::__dev::SchemaReferences + for<'t> utoipa::__dev::Tags<'t>,
    {
        Self {
            name,
            add: add_operation::<P>,
        }
    }
}

/// Names of every command served by the generic handler (`http = ..`).
pub fn http_command_names() -> impl Iterator<Item = &'static str> {
    inventory::iter::<CommandOpenApi>
        .into_iter()
        .map(|entry| entry.name)
}

#[cfg(feature = "openapi")]
fn add_operation<P>(openapi: &mut utoipa::openapi::OpenApi)
where
    P: utoipa::Path + utoipa::__dev::SchemaReferences + for<'t> utoipa::__dev::Tags<'t>,
{
    // `#[openapi(paths(..))]` applies a path's tags when it registers it;
    // runtime registration has to do the same.
    let mut operation = P::operation();
    let tags: Vec<String> = <P as utoipa::__dev::Tags>::tags()
        .into_iter()
        .map(str::to_string)
        .collect();
    if !tags.is_empty() {
        operation.tags = Some(tags);
    }
    openapi
        .paths
        .add_path_operation(P::path(), P::methods(), operation);
    let mut schemas = Vec::new();
    P::schemas(&mut schemas);
    let components = openapi
        .components
        .get_or_insert_with(utoipa::openapi::Components::default);
    for (name, schema) in schemas {
        components.schemas.entry(name).or_insert(schema);
    }
}

/// Add every generated command operation to `openapi`.
#[cfg(feature = "openapi")]
pub fn add_command_paths(openapi: &mut utoipa::openapi::OpenApi) {
    for entry in inventory::iter::<CommandOpenApi> {
        (entry.add)(openapi);
    }
}
