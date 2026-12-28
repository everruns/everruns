#![allow(clippy::unwrap_used, clippy::expect_used)]

// Integration tests for SubagentCapability
//
// Direct subagent creation tools were retired in favor of the unified
// spawn_agent dispatcher; this file keeps capability metadata coverage.

use everruns_capabilities::capabilities::SubagentCapability;
use everruns_core::capabilities::{Capability, CapabilityStatus};

// =============================================================================
// 1. Capability registration
// =============================================================================

#[test]
fn test_subagent_capability_registration() {
    let cap = SubagentCapability;

    assert_eq!(cap.id(), "subagents");
    assert_eq!(cap.name(), "Subagents");
    assert_eq!(cap.status(), CapabilityStatus::Available);
    assert!(cap.tools().is_empty());
    assert!(cap.system_prompt_addition().is_some());
    assert_eq!(cap.features(), vec!["subagents"]);

    // Verify the system prompt instructs delegation (spawning subagents) and
    // mentions blueprints. Matches the prose wording of SUBAGENT_SYSTEM_PROMPT
    // ("Spawn subagents …"), which does not contain the literal tool name
    let prompt = cap.system_prompt_addition().unwrap();
    assert!(
        prompt.contains("Spawn subagents"),
        "prompt should instruct spawning subagents, got: {prompt}"
    );
    assert!(prompt.contains("blueprint"));
}

// test_subagent_capability_metadata was removed: it only asserted the
// capability's hardcoded icon/category/description getters against the exact
// literals those getters return, with no behavior behind the echo.
