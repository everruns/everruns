//! Tests of the generated OpenAPI document (`ApiDoc`).
//!
//! Built only with the `openapi` feature (`required-features`), which also
//! builds `export-openapi`; CI's OpenAPI freshness job runs both. Other server
//! builds compile no `#[utoipa::path]` operations (`src/openapi/mod.rs`).

mod command_operations_test;
mod coverage_test;
mod descriptions_test;
mod sdk_metadata_test;
