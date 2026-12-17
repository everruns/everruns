//! The committed OpenAPI document the server serves (`docs/api/openapi.json`).
//! `openapi` generates it with the `openapi` feature; CI keeps the two equal.

use std::sync::LazyLock;

/// The committed OpenAPI document, as served at `/api-doc/openapi.json`.
pub const DOCUMENT: &str = include_str!("../../../docs/api/openapi.json");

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
