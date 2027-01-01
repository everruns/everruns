#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Live check that Daytona's OpenAPI specs still match the vendored copies
//! the Daytona client is generated from.
//!
//! Gated like `daytona_live_api_test`: feature `daytona-live-tests` and
//! `DAYTONA_API_KEY` (missing key panics, so CI cannot report false green).

#![cfg(feature = "daytona-live-tests")]

use serde_json::Value;

fn require_api_key() {
    assert!(
        std::env::var("DAYTONA_API_KEY").is_ok_and(|key| !key.trim().is_empty()),
        "DAYTONA_API_KEY not set — live tests require real credentials (fail-closed policy)"
    );
}

/// The two v2 specs are public. Checking their wire contract no longer
/// creates disposable v0 compute simply to retrieve an old daemon schema.
#[tokio::test]
async fn test_live_openapi_matches_vendored() {
    require_api_key();
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("everruns-daytona-contract/1.0")
        .build()
        .unwrap();
    let mut specs = Vec::new();
    for url in [
        "https://api.daytona.com/openapi.json",
        "https://www.daytona.com/docs/toolbox-openapi.json",
    ] {
        let spec = http
            .get(url)
            .send()
            .await
            .expect("fetch Daytona v2 contract")
            .error_for_status()
            .expect("Daytona spec HTTP success")
            .json::<Value>()
            .await
            .expect("Daytona v2 spec JSON");
        specs.push(spec);
    }
    let manifest: Value =
        serde_json::from_str(include_str!("../openapi/daytona/v2-contract.json")).unwrap();
    for (key, spec) in [("management", &specs[0]), ("toolbox", &specs[1])] {
        let contract = &manifest[key];
        for operation in contract["operations"].as_array().unwrap() {
            let path = operation["path"].as_str().unwrap();
            let method = operation["method"].as_str().unwrap();
            assert!(
                spec["paths"][path][method].is_object(),
                "Daytona v2 {key} lost {method} {path}"
            );
        }
        for (name, fields) in contract["fields"].as_object().unwrap() {
            let schema = &spec["components"]["schemas"][name];
            assert!(schema.is_object(), "Daytona v2 missing schema {name}");
            for field in fields.as_array().unwrap() {
                let field = field.as_str().unwrap();
                assert!(
                    schema["properties"][field].is_object(),
                    "Daytona v2 {name} missing field {field}"
                );
            }
        }
    }
}
