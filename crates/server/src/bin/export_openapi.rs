// Export OpenAPI specification as JSON
//
// Usage: ./scripts/export-openapi.sh (cargo run -p everruns-server --features openapi --bin export-openapi)
//
// This binary generates the OpenAPI spec without starting the full API server.
// It's useful for CI/CD pipelines and documentation builds.

use everruns_server::openapi::ApiDoc;

fn main() {
    println!("{}", ApiDoc::to_json());
}
