//! Command parameter and output schemas, committed.
//!
//! Decision (2026-12-17): the schemas the command catalog, MCP discovery and
//! the HTTP adapters report are generated at build time, like the OpenAPI
//! document (`crate::openapi`). With the `openapi` feature, each command's
//! `Command::param_schema` / `Command::output_schema` build them from
//! utoipa's `ToSchema` derives, and `export-openapi --command-schemas` writes
//! them to `crates/server/command-schemas.json`; CI's OpenAPI freshness check
//! fails when the committed file differs. Every other build reads that file,
//! so it compiles none of the ~2,200 `ToSchema` derives (here and in
//! everruns-core/-capabilities/-contracts) or utoipa itself.

use super::Command;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
#[cfg(not(feature = "openapi"))]
use std::sync::LazyLock;

/// One command's schemas, keyed by command name in the committed file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandSchemas {
    pub param_schema: Value,
    pub output_schema: Value,
}

#[cfg(not(feature = "openapi"))]
const FILE: &str = include_str!("../../../command-schemas.json");

#[cfg(not(feature = "openapi"))]
static COMMITTED: LazyLock<BTreeMap<String, CommandSchemas>> = LazyLock::new(|| {
    serde_json::from_str(FILE).expect("crates/server/command-schemas.json is valid")
});

#[cfg(not(feature = "openapi"))]
fn committed<C: Command>(pick: fn(&CommandSchemas) -> &Value) -> Value {
    let name = C::meta().name;
    match COMMITTED.get(name) {
        Some(entry) => pick(entry).clone(),
        // A command outside the inventory (tests), or a stale file, which the
        // freshness check rejects: the command's own schema, which is exact
        // when written by hand and an open object when derived.
        None => {
            let entry = CommandSchemas {
                param_schema: <C as Command>::param_schema(),
                output_schema: <C as Command>::output_schema(),
            };
            pick(&entry).clone()
        }
    }
}

/// The parameter schema of `C`, as `CommandDescriptor::param_schema` reports it.
pub fn param_schema<C: Command>() -> Value {
    #[cfg(feature = "openapi")]
    {
        <C as Command>::param_schema()
    }
    #[cfg(not(feature = "openapi"))]
    {
        committed::<C>(|entry| &entry.param_schema)
    }
}

/// The output schema of `C`, as `CommandDescriptor::output_schema` reports it.
pub fn output_schema<C: Command>() -> Value {
    #[cfg(feature = "openapi")]
    {
        <C as Command>::output_schema()
    }
    #[cfg(not(feature = "openapi"))]
    {
        committed::<C>(|entry| &entry.output_schema)
    }
}

/// Every registered command's schemas, generated from the derives: what
/// `export-openapi --command-schemas` writes.
#[cfg(feature = "openapi")]
pub fn generate() -> BTreeMap<String, CommandSchemas> {
    let mut out = BTreeMap::new();
    for desc in inventory::iter::<super::CommandDescriptor> {
        let name = (desc.meta)().name;
        let entry = CommandSchemas {
            param_schema: (desc.param_schema)(),
            output_schema: (desc.output_schema)(),
        };
        if let Some(previous) = out.insert(name.to_string(), entry.clone()) {
            assert_eq!(
                previous, entry,
                "two commands named {name} declare different schemas"
            );
        }
    }
    out
}

/// The committed schemas, parsed. Tests compare them with [`generate`].
#[cfg(not(feature = "openapi"))]
pub fn committed_all() -> &'static BTreeMap<String, CommandSchemas> {
    &COMMITTED
}
