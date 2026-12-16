//! The OpenAPI document of the Everruns API.
//!
//! Decision (2026-12-16): the document is generated at build time, not at
//! startup. With the `openapi` feature, [`ApiDoc`] builds it from utoipa's
//! derives and path operations; `export-openapi` writes it to
//! `docs/api/openapi.json`, and CI's OpenAPI freshness check fails when the
//! committed file differs. The running server serves that committed file
//! ([`document`]), so its builds skip the ~1,500 schema derives and ~500 path
//! operations (`everruns-openapi-switch`).

#[cfg(feature = "openapi")]
mod channel_aliases;
#[cfg(feature = "openapi")]
mod documentation;
#[cfg(feature = "openapi")]
mod spec;

#[cfg(feature = "openapi")]
pub use spec::ApiDoc;

use std::sync::LazyLock;

/// The committed OpenAPI document, as served at `/api-doc/openapi.json`.
pub const DOCUMENT: &str = include_str!("../../../../docs/api/openapi.json");

static PARSED: LazyLock<serde_json::Value> =
    LazyLock::new(|| serde_json::from_str(DOCUMENT).expect("docs/api/openapi.json is valid JSON"));

/// The committed OpenAPI document, parsed.
pub fn document() -> &'static serde_json::Value {
    &PARSED
}

/// Every path the document lists (`/v1/agents/{agent_id}`, ...).
pub fn documented_paths() -> impl Iterator<Item = &'static str> {
    document()["paths"]
        .as_object()
        .into_iter()
        .flat_map(|paths| paths.keys().map(String::as_str))
}

#[cfg(test)]
mod tests {
    #[test]
    fn committed_document_lists_paths() {
        assert!(super::documented_paths().any(|path| path == "/v1/actors/me"));
    }

    /// The served document is the one `export-openapi` writes.
    #[cfg(feature = "openapi")]
    #[test]
    fn committed_document_has_the_generated_paths() {
        use utoipa::OpenApi as _;
        let generated = super::ApiDoc::openapi();
        let committed: std::collections::BTreeSet<&str> = super::documented_paths().collect();
        let fresh: std::collections::BTreeSet<&str> =
            generated.paths.paths.keys().map(String::as_str).collect();
        assert_eq!(committed, fresh, "run ./scripts/export-openapi.sh");
    }
}
