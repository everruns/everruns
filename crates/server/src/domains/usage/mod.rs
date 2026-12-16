// Usage domain — LLM usage and cost accounting.
//
// Records each `llm.generation` into `llm_generations` and the session/agent
// totals (`tracking`). Budget debits stay with `domains::budgets`.

pub mod tracking;

pub use tracking::UsageTrackingListener;
