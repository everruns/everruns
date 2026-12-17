// Export OpenAPI specification as JSON
//
// Usage: ./scripts/export-openapi.sh (cargo run -p everruns-server --features openapi --bin export-openapi)
//
// This binary generates the OpenAPI spec without starting the full API server.
// It's useful for CI/CD pipelines and documentation builds.
//
// `--command-schemas` prints the command parameter and output schemas instead
// (crates/server/command-schemas.json, `domains::common::command_schemas`).

use everruns_server::domains::common::command_schemas;
use everruns_server::openapi::ApiDoc;

fn main() {
    if std::env::args().any(|arg| arg == "--command-schemas") {
        let schemas = command_schemas::generate();
        let json = serde_json::to_string_pretty(&schemas).expect("command schemas serialize");
        println!("{json}");
    } else {
        println!("{}", ApiDoc::to_json());
    }
}
