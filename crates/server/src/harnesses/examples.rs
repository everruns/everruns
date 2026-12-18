//! Harness examples — adoptable templates analogous to agent examples.
//!
//! Decision (2026-12-18 harness redesign): the catalogue is empty. Coding is a
//! built-in preset now and Data Analyst was retired; the endpoints and commands
//! that list and adopt examples go with harness CRUD.

use crate::domains::harnesses::record::BuiltInHarnessDefinition;

/// A harness example wrapping a `BuiltInHarnessDefinition` with adoption
/// metadata (dev gating).
pub struct HarnessExampleDef {
    /// Underlying harness definition (name, prompt, capabilities, parent name…).
    pub definition: BuiltInHarnessDefinition,
    /// If true, only available when experimental features are enabled.
    pub dev_only: bool,
}

/// Adoptable harness examples in display order.
///
/// Each example is filtered at request time by capability registration, so an
/// example only appears when its required plugins are available.
pub fn harness_examples() -> Vec<HarnessExampleDef> {
    Vec::new()
}

/// Look up a harness example by its `name`.
pub fn find_harness_example(name: &str) -> Option<HarnessExampleDef> {
    harness_examples()
        .into_iter()
        .find(|ex| ex.definition.name == name)
}
