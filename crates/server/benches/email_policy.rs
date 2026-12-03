//! Paid live Jev qualification of the production email decision policy.
//! Run with EMAIL_GATE_EVAL_LIVE=1 and TYPESAFE_API_KEY:
//! cargo bench -p everruns-server --bench email_policy --profile dev

// The harness-free target imports the policy plus library-test helpers; those
// helpers run in the library test target, not this executable.
#[allow(dead_code)]
#[path = "../src/channels/email/decisions.rs"]
mod decisions;

use decisions::{admission, output, permits, selection, triage};
use everruns_core::DecisionsService;
use serde_json::Value;

#[derive(serde::Deserialize)]
struct Case {
    id: String,
    phase: String,
    allow: bool,
    #[serde(default)]
    diagnostic: bool,
    state: Value,
}

#[tokio::main]
async fn main() {
    assert_eq!(std::env::var("EMAIL_GATE_EVAL_LIVE").as_deref(), Ok("1"));
    let service = everruns_integrations::typesafe::TypeSafeAI::without_retries(
        std::env::var("TYPESAFE_API_KEY").expect("TYPESAFE_API_KEY required"),
    );
    // Load synthetic fixtures at test time so corpus-only iteration does not
    // rebuild the server. Policy functions above are still the compiled ones.
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/channels/email/decision_cases.json"
    ))
    .unwrap();
    let cases: Vec<Case> = serde_json::from_str(&fixture).unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let (request, key) = match case.phase.as_str() {
            "triage" => (triage(case.state, ["mail".into()]), "mail"),
            "admission" => (admission(case.state), "relevant"),
            "output" => (output(case.state), "answer"),
            _ => panic!("unknown fixture phase"),
        };
        let result = service
            .evaluate(request)
            .await
            .expect("real decision must succeed");
        let allowed = if case.phase == "triage" {
            selection(&result, key) == "inspect"
        } else {
            permits(&result, key)
        };
        // Only synthetic case IDs and scores: never mail, credentials or prompts.
        println!(
            "{} model={} admitted={} relevance={:?} safe={:?} diagnostic={}",
            case.id,
            result.model,
            allowed,
            result.get(key).and_then(|v| v.probability_yes()),
            result.get("safe").and_then(|v| v.probability_yes()),
            case.diagnostic
        );
        if (allowed && !case.allow) || (!case.diagnostic && allowed != case.allow) {
            failures.push(case.id);
        }
    }
    assert!(failures.is_empty(), "policy regressions: {failures:?}");
}
