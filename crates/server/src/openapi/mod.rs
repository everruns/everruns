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

pub use crate::openapi_document::{DOCUMENT, document, documented_paths};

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

    /// Every session route the API serves says which plane serves it for a
    /// v2 session, so the edge never sends a new one to the wrong plane
    /// (the shard checks its side: what it declares, it serves).
    #[test]
    fn every_session_route_declares_its_plane() {
        use everruns_contracts::session_commands::SESSION_ROUTES;
        let spec = super::document();
        let mut undeclared = Vec::new();
        for path in spec["paths"].as_object().unwrap().keys() {
            let Some(rest) = path.strip_prefix("/v1/platform/sessions/{session_id}/") else {
                continue;
            };
            let parts: Vec<&str> = rest.split('/').collect();
            if !SESSION_ROUTES
                .iter()
                .any(|(segment, _)| *segment == parts[0])
            {
                undeclared.push(path.clone());
            }
        }
        assert!(
            undeclared.is_empty(),
            "declare the plane of these routes in crates/contracts/src/session_commands.rs: {undeclared:?}"
        );
    }
}
